//! On X11 the owner of `CLIPBOARD` keeps the data and sends it to each app that asks. `letme`
//! owns it from a thread with its own connection, which answers until another app takes over.

use std::mem;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use super::{Connection, Settings, Shared, lock};
use crate::backend::sync::{Ended, ending, tell};
use crate::backend::{Clipboard, Keeper, timing};
use crate::proto::mime;
use crate::proto::x11::{self as proto, Event, Property, SelectionRequest, event_mask};
use crate::{Content, Error, ProtocolError, Result, TEXT_MIME};

/// Targets that describe the selection or act on it rather than hold its data, and `TEXT`, which
/// asks the owner to pick the encoding.
const NOT_DATA: [&str; 8] = [
    "TARGETS",
    "MULTIPLE",
    "TIMESTAMP",
    "SAVE_TARGETS",
    "DELETE",
    "INSERT_SELECTION",
    "INSERT_PROPERTY",
    "TEXT",
];

pub(crate) struct X11Clipboard {
    connection: Shared,
    settings: Settings,
    /// The window that receives what [`Clipboard::read`] asks for, made on first use.
    requestor: Option<u32>,
    /// The requestor window, each time an app has fetched what this process owns. It ends when
    /// the owner thread does.
    fetched: Option<Receiver<u32>>,
    /// The end of the last owner thread.
    owner_ended: Option<Ended>,
    /// The type and format of each target [`Clipboard::save`] read, by target, for
    /// [`Clipboard::restore`].
    forms: Vec<(u32, Form)>,
}

/// What a property's value is besides its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Form {
    kind: u32,
    /// 8, 16 or 32: the size in bits of one item.
    format: u8,
}

impl X11Clipboard {
    pub(crate) fn new(connection: Shared, settings: Settings) -> Self {
        Self {
            connection,
            settings,
            requestor: None,
            fetched: None,
            owner_ended: None,
            forms: Vec::new(),
        }
    }

    fn own(&mut self, contents: Vec<Content>, forms: Vec<(u32, Form)>) -> Result<()> {
        let (owned, owned_receiver) = mpsc::channel();
        let (fetched, fetched_receiver) = mpsc::channel();
        let (owner_ending, owner_ended) = ending();
        let settings = self.settings.clone();
        thread::Builder::new()
            .name("letme-clipboard".to_owned())
            .spawn(move || {
                serve(&settings, &contents, forms, &owned, &fetched);
                drop(owner_ending);
            })
            .map_err(Error::Thread)?;
        owned_receiver
            .recv()
            .unwrap_or_else(|_thread_ended| Err(not_owned()))?;
        self.fetched = Some(fetched_receiver);
        self.owner_ended = Some(owner_ended);
        Ok(())
    }

    /// Leaves `CLIPBOARD` without an owner. The X server tells the owner thread, which ends.
    fn clear(&mut self) -> Result<()> {
        let mut connection = lock(&self.connection);
        let clipboard = connection.atom("CLIPBOARD")?;
        connection.send(proto::set_selection_owner(
            proto::NONE,
            clipboard,
            proto::CURRENT_TIME,
        ))?;
        connection.sync()
    }
}

impl Clipboard for X11Clipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        self.own(vec![content], Vec::new())
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        let mut connection = lock(&self.connection);
        let requestor = requestor(&mut connection, &mut self.requestor)?;
        read_selection(&mut connection, requestor, mime)
    }

    /// Each target the owner lists, by its atom's name, except those in [`NOT_DATA`].
    fn save(&mut self) -> Result<Vec<Content>> {
        let mut connection = lock(&self.connection);
        let requestor = requestor(&mut connection, &mut self.requestor)?;
        let targets = connection.atom("TARGETS")?;
        self.forms.clear();
        let Some(listed) = convert(&mut connection, requestor, targets)? else {
            return Ok(Vec::new());
        };
        let mut saved = Vec::new();
        for target in listed.words() {
            let name = connection.atom_name(target)?;
            if NOT_DATA.contains(&name.as_str()) {
                continue;
            }
            let Some(reply) = convert(&mut connection, requestor, target)? else {
                continue;
            };
            if let Some(form) = form_of(&reply) {
                self.forms.push((target, form));
            }
            saved.push(Content::new(name, reply.value));
        }
        Ok(saved)
    }

    fn restore(&mut self, saved: Vec<Content>) -> Result<()> {
        let forms = mem::take(&mut self.forms);
        if saved.is_empty() {
            return self.clear();
        }
        self.own(saved, forms)
    }

    /// Waits for a read by the app with the keyboard focus, the one the paste went to. A
    /// clipboard manager reads every new clipboard at once, and its read must not end the wait.
    fn wait_for_reader(&mut self, timeout: Duration) {
        let Some(fetched) = &self.fetched else {
            return;
        };
        let target = {
            let mut connection = lock(&self.connection);
            let focused = connection.focused_window().ok().flatten();
            focused.map(|window| connection.client_of(window))
        };
        let deadline = timing::deadline(timeout);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            let Ok(requestor) = fetched.recv_timeout(left) else {
                return;
            };
            if target.is_none_or(|client| lock(&self.connection).client_of(requestor) == client) {
                return;
            }
        }
    }

    fn keeper(&mut self) -> Option<Keeper> {
        let owner_ended = self.owner_ended.clone()?;
        Some(Box::new(move |timeout| owner_ended.wait(timeout)))
    }
}

fn requestor(connection: &mut Connection, window: &mut Option<u32>) -> Result<u32> {
    if let Some(window) = *window {
        return Ok(window);
    }
    let made = connection.new_id()?;
    let root = connection.root();
    let mask = event_mask::PROPERTY_CHANGE;
    connection.send(proto::create_input_window(made, root, mask))?;
    Ok(*window.insert(made))
}

/// The reply's type and format, unless the owner wrote no property.
fn form_of(reply: &Property) -> Option<Form> {
    let written = reply.kind != proto::NONE && matches!(reply.format, 8 | 16 | 32);
    written.then_some(Form {
        kind: reply.kind,
        format: reply.format,
    })
}

/// Asks the owner which types it offers first, and then for the first of the names of `mime` it
/// lists: some owners, `xclip` among them, send their data for any type asked for. An owner that
/// lists none is asked for each name in turn.
fn read_selection(
    connection: &mut Connection,
    requestor: u32,
    mime: &str,
) -> Result<Option<Vec<u8>>> {
    let mut wanted = Vec::new();
    for name in target_names(mime) {
        wanted.push(connection.atom(name)?);
    }
    let targets = connection.atom("TARGETS")?;
    if let Some(offered) = convert(connection, requestor, targets)? {
        let offered = offered.words();
        wanted.retain(|target| offered.contains(target));
        wanted.truncate(1);
    }
    for target in wanted {
        if let Some(reply) = convert(connection, requestor, target)? {
            return Ok(Some(reply.value));
        }
    }
    Ok(None)
}

/// The clipboard's data as `target`, or `None` when the owner refuses or nobody owns it. An
/// answer to an earlier request, late after it timed out, is not this one's.
fn convert(connection: &mut Connection, requestor: u32, target: u32) -> Result<Option<Property>> {
    let clipboard = connection.atom("CLIPBOARD")?;
    let property = connection.atom("LETME_SELECTION")?;
    let convert = proto::ConvertSelection {
        requestor,
        selection: clipboard,
        target,
        property,
    };
    connection.send(proto::convert_selection(&convert))?;

    let deadline = timing::deadline(timing::SELECTION_REPLY);
    let answered = loop {
        match connection.next_event(Some(deadline))? {
            Some(Event::SelectionNotify {
                requestor: to,
                selection,
                target: answered_target,
                property: answered,
            }) if (to, selection, answered_target) == (requestor, clipboard, target) => {
                break answered;
            }
            Some(_) => {}
            None => return Err(Error::NoAnswer),
        }
    };
    if answered == proto::NONE {
        return Ok(None);
    }
    let value = connection.property(requestor, property, true)?;
    if value.kind == connection.atom("INCR")? {
        return read_incremental(connection, requestor, property).map(Some);
    }
    Ok(Some(value))
}

/// Data too large for one request comes in pieces: the owner writes the next piece each time the
/// requestor deletes the last one, and ends with an empty piece.
fn read_incremental(
    connection: &mut Connection,
    requestor: u32,
    property: u32,
) -> Result<Property> {
    let mut whole = Property {
        kind: proto::NONE,
        format: 8,
        value: Vec::new(),
    };
    loop {
        let deadline = timing::deadline(timing::SELECTION_REPLY);
        match connection.next_event(Some(deadline))? {
            Some(Event::PropertyNewValue { window, atom })
                if window == requestor && atom == property =>
            {
                let piece = connection.property(requestor, property, true)?;
                if piece.value.is_empty() {
                    return Ok(whole);
                }
                (whole.kind, whole.format) = (piece.kind, piece.format);
                whole.value.extend_from_slice(&piece.value);
            }
            Some(_) => {}
            None => return Err(Error::NoAnswer),
        }
    }
}

/// The targets a read of `mime` asks for, in order: text by its X11 name, `UTF8_STRING`, which
/// every X11 app knows, then by its MIME names, which some apps offer instead.
fn target_names(mime: &str) -> Vec<&str> {
    let names = mime::names(mime);
    if mime != TEXT_MIME {
        return names;
    }
    let mut ordered = vec![UTF8_STRING];
    ordered.extend(names.into_iter().filter(|&name| name != UTF8_STRING));
    ordered
}

const UTF8_STRING: &str = "UTF8_STRING";

fn not_owned() -> Error {
    Error::Protocol(ProtocolError::new(
        "the X server did not let letme own the clipboard",
    ))
}

/// The owner thread. Sends one message on `ready` once it owns the clipboard or failed to, and
/// the requestor window on `fetched` each time an app has the data. Once another app owns the
/// clipboard, it finishes the transfers under way and ends.
fn serve(
    settings: &Settings,
    contents: &[Content],
    forms: Vec<(u32, Form)>,
    ready: &Sender<Result<()>>,
    fetched: &Sender<u32>,
) {
    let mut owner = match Owner::take(settings, contents, forms) {
        Ok(owner) => owner,
        Err(error) => {
            tell(ready, Err(error));
            return;
        }
    };
    tell(ready, Ok(()));
    while !owner.done() {
        let deadline = owner
            .transfers
            .iter()
            .map(|transfer| transfer.deadline)
            .min();
        match owner.connection.next_event(deadline) {
            Ok(Some(event)) => {
                if let Some(requestor) = owner.handle(event, contents) {
                    tell(fetched, requestor);
                }
            }
            Ok(None) => owner.drop_stalled(),
            Err(Error::Disconnected(_)) => return,
            Err(_) => {}
        }
    }
}

struct Owner {
    connection: Connection,
    clipboard: u32,
    targets: u32,
    incr: u32,
    /// Each target this owner answers, as an atom, with the index of the content it sends.
    offered: Vec<(u32, usize)>,
    /// The type and format a target goes as, when not as bytes of its own type.
    forms: Vec<(u32, Form)>,
    owns: bool,
    transfers: Vec<Transfer>,
}

/// Data too large for one request, sent in pieces: the next one each time the requestor deletes
/// the last, then an empty one.
struct Transfer {
    requestor: u32,
    property: u32,
    form: Form,
    content: usize,
    sent: usize,
    /// When the requestor must have taken the last piece.
    deadline: Instant,
    ended: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Refused,
    Listed,
    Sent,
    /// The first of the pieces went out.
    Started,
}

/// A `ChangeProperty` request's bytes before the value, and the most its padding adds.
const CHANGE_PROPERTY_HEAD: usize = 24 + 3;

impl Owner {
    fn take(settings: &Settings, contents: &[Content], forms: Vec<(u32, Form)>) -> Result<Self> {
        let mut owner = Self::new(Connection::open(settings)?, contents, forms)?;
        let window = owner.connection.new_id()?;
        let root = owner.connection.root();
        let connection = &mut owner.connection;
        connection.send(proto::create_input_window(window, root, 0))?;
        connection.send(proto::set_selection_owner(
            window,
            owner.clipboard,
            proto::CURRENT_TIME,
        ))?;
        let reply = connection.call(proto::get_selection_owner(owner.clipboard))?;
        if proto::read_selection_owner(&reply) != Some(window) {
            return Err(not_owned());
        }
        Ok(owner)
    }

    fn new(
        mut connection: Connection,
        contents: &[Content],
        forms: Vec<(u32, Form)>,
    ) -> Result<Self> {
        Ok(Self {
            clipboard: connection.atom("CLIPBOARD")?,
            targets: connection.atom("TARGETS")?,
            incr: connection.atom("INCR")?,
            offered: offered(&mut connection, contents)?,
            forms,
            connection,
            owns: true,
            transfers: Vec::new(),
        })
    }

    fn done(&self) -> bool {
        !self.owns && self.transfers.is_empty()
    }

    /// Acts on one event. The requestor window when it has the data now.
    fn handle(&mut self, event: Event, contents: &[Content]) -> Option<u32> {
        match event {
            Event::SelectionRequest(request) if request.selection == self.clipboard => {
                let answer = self.answer(contents, &request);
                matches!(answer, Ok(Answer::Sent)).then_some(request.requestor)
            }
            Event::SelectionClear { selection } if selection == self.clipboard => {
                self.owns = false;
                None
            }
            Event::PropertyDeleted { window, atom } => {
                let ended = self.next_piece(contents, window, atom);
                matches!(ended, Ok(true)).then_some(window)
            }
            Event::SelectionRequest(_)
            | Event::SelectionClear { .. }
            | Event::SelectionNotify { .. }
            | Event::PropertyNewValue { .. }
            | Event::Other => None,
        }
    }

    /// Answers one request: the list of types, the data, the first piece of it, or a refusal.
    fn answer(&mut self, contents: &[Content], request: &SelectionRequest) -> Result<Answer> {
        let property = if request.property == proto::NONE {
            request.target
        } else {
            request.property
        };
        let content = self
            .offered
            .iter()
            .find(|&&(target, _)| target == request.target)
            .map(|&(_, content)| content);
        let answer = if request.target == self.targets {
            self.list(request.requestor, property)?;
            Answer::Listed
        } else if let Some(content) = content {
            self.send_data(request, property, contents, content)?
        } else {
            Answer::Refused
        };
        let answered = if answer == Answer::Refused {
            proto::NONE
        } else {
            property
        };
        let notify = proto::selection_notify(
            request.time,
            request.requestor,
            self.clipboard,
            request.target,
            answered,
        );
        self.connection
            .send(proto::send_event(request.requestor, 0, &notify))?;
        self.connection.sync()?;
        Ok(answer)
    }

    fn list(&mut self, requestor: u32, property: u32) -> Result<()> {
        let mut atoms = vec![self.targets];
        atoms.extend(self.offered.iter().map(|&(target, _)| target));
        let value: Vec<u8> = atoms.iter().flat_map(|atom| atom.to_le_bytes()).collect();
        self.change(&proto::ChangeProperty {
            window: requestor,
            property,
            kind: proto::ATOM,
            format: 32,
            value: &value,
        })
    }

    /// Data longer than one request takes goes as `INCR`: the requestor learns its size, and the
    /// owner watches the requestor's properties for the deletions that ask for each piece.
    fn send_data(
        &mut self,
        request: &SelectionRequest,
        property: u32,
        contents: &[Content],
        content: usize,
    ) -> Result<Answer> {
        let data = contents.get(content).map_or(&[][..], Content::data);
        let form = self.form(request.target);
        let fits = data
            .len()
            .checked_add(CHANGE_PROPERTY_HEAD)
            .is_some_and(|length| length <= self.connection.max_request_bytes());
        if fits {
            self.change(&proto::ChangeProperty {
                window: request.requestor,
                property,
                kind: form.kind,
                format: form.format,
                value: data,
            })?;
            return Ok(Answer::Sent);
        }
        let mask = event_mask::PROPERTY_CHANGE;
        self.connection
            .send(proto::select_events(request.requestor, mask))?;
        let size = u32::try_from(data.len()).unwrap_or(u32::MAX);
        self.change(&proto::ChangeProperty {
            window: request.requestor,
            property,
            kind: self.incr,
            format: 32,
            value: &size.to_le_bytes(),
        })?;
        self.transfers.push(Transfer {
            requestor: request.requestor,
            property,
            form,
            content,
            sent: 0,
            deadline: timing::deadline(timing::SELECTION_REPLY),
            ended: false,
        });
        Ok(Answer::Started)
    }

    /// The type and format the data for `target` goes as.
    fn form(&self, target: u32) -> Form {
        let saved = self.forms.iter().find(|&&(saved, _)| saved == target);
        saved.map_or(
            Form {
                kind: target,
                format: 8,
            },
            |&(_, form)| form,
        )
    }

    /// Sends the next piece once the requestor deleted the last. `true` when it deleted the
    /// empty piece, which ends the transfer.
    fn next_piece(&mut self, contents: &[Content], window: u32, property: u32) -> Result<bool> {
        let quarter = self.connection.max_request_bytes() / 4;
        // Whole 32-bit items, so that a piece splits no item of any format.
        let piece_length = quarter.saturating_sub(quarter % 4);
        let Some(index) = self
            .transfers
            .iter()
            .position(|transfer| (transfer.requestor, transfer.property) == (window, property))
        else {
            return Ok(false);
        };
        let Some(transfer) = self.transfers.get_mut(index) else {
            return Ok(false);
        };
        if transfer.ended {
            self.transfers.swap_remove(index);
            self.unwatch(window);
            return Ok(true);
        }
        let data = contents
            .get(transfer.content)
            .map_or(&[][..], Content::data);
        let end = transfer.sent.saturating_add(piece_length).min(data.len());
        let piece = data.get(transfer.sent..end).unwrap_or(&[]);
        transfer.sent = end;
        transfer.ended = piece.is_empty();
        transfer.deadline = timing::deadline(timing::SELECTION_REPLY);
        let form = transfer.form;
        self.change(&proto::ChangeProperty {
            window,
            property,
            kind: form.kind,
            format: form.format,
            value: piece,
        })?;
        Ok(false)
    }

    /// Gives up on requestors that stopped taking pieces.
    fn drop_stalled(&mut self) {
        let now = Instant::now();
        let (live, stalled): (Vec<Transfer>, Vec<Transfer>) = mem::take(&mut self.transfers)
            .into_iter()
            .partition(|transfer| transfer.deadline > now);
        self.transfers = live;
        for transfer in stalled {
            self.unwatch(transfer.requestor);
        }
    }

    /// Stops the property changes of `requestor` reaching this owner once no transfer to it is
    /// left. The window may be gone by then, and the sync takes the server's error for it here
    /// rather than in a later answer; a lost connection shows at the next event.
    fn unwatch(&mut self, requestor: u32) {
        if self
            .transfers
            .iter()
            .any(|transfer| transfer.requestor == requestor)
        {
            return;
        }
        let _no_harm = self
            .connection
            .send(proto::select_events(requestor, 0))
            .and_then(|_| self.connection.sync());
    }

    fn change(&mut self, change: &proto::ChangeProperty<'_>) -> Result<()> {
        self.connection
            .send(proto::change_property(change))
            .map(|_| ())
    }
}

/// Each target the contents go by, as an atom, with the content it gives. Text goes by
/// `UTF8_STRING`, the name every X11 app knows, and `text/plain` too.
fn offered(connection: &mut Connection, contents: &[Content]) -> Result<Vec<(u32, usize)>> {
    let mut offered = Vec::new();
    for (name, index) in mime::offered(contents) {
        offered.push((connection.atom(name)?, index));
    }
    Ok(offered)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, selection_notify};
    use super::*;

    const CHANGE_WINDOW_ATTRIBUTES: u8 = 2;
    const CHANGE_PROPERTY: u8 = 18;
    const GET_ATOM_NAME: u8 = 17;
    const GET_PROPERTY: u8 = 20;
    const CONVERT_SELECTION: u8 = 24;
    const GET_INPUT_FOCUS: u8 = 43;
    const REQUESTOR: u32 = 0x0040_0001;
    const PROPERTY: u32 = 900;

    fn clipboard_on(connection: Connection) -> X11Clipboard {
        let settings = Settings {
            display: String::new(),
            authority: None,
            hostname: Vec::new(),
        };
        X11Clipboard::new(Arc::new(Mutex::new(connection)), settings)
    }

    /// A clipboard whose owner lists `listed` as its targets and answers each with its name. The
    /// targets asked for go to `asked`.
    fn owned_as(listed: &'static [&'static str]) -> (X11Clipboard, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let mut target = 0;
        let connection = fake_server::serve(move |request, atoms| match request.opcode {
            CONVERT_SELECTION => {
                let (clipboard, asked_for, into) =
                    (request.word(1), request.word(2), request.word(3));
                target = asked_for;
                selection_notify(REQUESTOR, clipboard, target, into)
            }
            GET_PROPERTY if target == atoms.get("TARGETS") => {
                let mut targets = vec![atoms.get("TARGETS")];
                targets.extend(listed.iter().map(|name| atoms.get(name)));
                let value = fake_server::words(&targets);
                fake_server::property(request.sequence, proto::ATOM, 32, &value)
            }
            GET_PROPERTY => {
                let name = listed
                    .iter()
                    .find(|name| atoms.get(name) == target)
                    .unwrap();
                log.lock().unwrap().push((*name).to_owned());
                fake_server::property(request.sequence, target, 8, name.as_bytes())
            }
            _ => Vec::new(),
        });
        (clipboard_on(connection), asked)
    }

    #[test]
    fn text_offered_only_by_a_mime_name_is_read_by_that_name() {
        let (mut clipboard, asked) = owned_as(&["text/plain"]);
        let read = clipboard.read(TEXT_MIME).unwrap();
        assert_eq!(read.as_deref(), Some(&b"text/plain"[..]));
        assert_eq!(*asked.lock().unwrap(), ["text/plain"]);
    }

    #[test]
    fn text_is_read_as_utf8_string_when_the_owner_offers_it() {
        let (mut clipboard, asked) = owned_as(&["text/plain", TEXT_MIME, "UTF8_STRING"]);
        let read = clipboard.read(TEXT_MIME).unwrap();
        assert_eq!(read.as_deref(), Some(&b"UTF8_STRING"[..]));
        assert_eq!(*asked.lock().unwrap(), ["UTF8_STRING"]);
    }

    #[test]
    fn text_is_asked_for_as_utf8_string_first_and_other_types_by_their_own_name() {
        let text = ["UTF8_STRING", TEXT_MIME, "text/plain"];
        assert_eq!(target_names(TEXT_MIME), text);
        assert_eq!(target_names("UTF8_STRING"), ["UTF8_STRING"]);
        assert_eq!(target_names("image/png"), ["image/png"]);
    }

    #[test]
    fn an_owner_that_never_answers_is_no_answer() {
        let connection = fake_server::serve(|_, _| Vec::new());
        let mut clipboard = clipboard_on(connection);
        let result = clipboard.read(TEXT_MIME);
        assert!(matches!(result, Err(Error::NoAnswer)), "{result:?}");
    }

    #[test]
    fn a_type_the_owner_does_not_list_is_not_asked_for() {
        let (mut clipboard, asked) = owned_as(&["image/png"]);
        assert_eq!(clipboard.read(TEXT_MIME).unwrap(), None);
        assert!(asked.lock().unwrap().is_empty());
    }

    /// A clipboard whose owner offers `TARGETS`, `TIMESTAMP`, text and a PNG image.
    #[test]
    fn a_save_takes_every_type_with_data() {
        let mut asked = 0;
        let connection = fake_server::serve(move |request, atoms| match request.opcode {
            CONVERT_SELECTION => {
                let (clipboard, target, into) = (request.word(1), request.word(2), request.word(3));
                asked = target;
                selection_notify(REQUESTOR, clipboard, target, into)
            }
            GET_PROPERTY => {
                let listed = ["TARGETS", "TIMESTAMP", "UTF8_STRING", "image/png"];
                let listed: Vec<u32> = listed.iter().map(|name| atoms.get(name)).collect();
                let value = if asked == atoms.get("TARGETS") {
                    fake_server::words(&listed)
                } else if asked == atoms.get("UTF8_STRING") {
                    b"text".to_vec()
                } else {
                    vec![0x89, b'P']
                };
                fake_server::property(request.sequence, asked, 8, &value)
            }
            GET_ATOM_NAME => atoms.name_reply(request.sequence, request.word(0)),
            _ => Vec::new(),
        });
        let mut clipboard = clipboard_on(connection);
        let saved = clipboard.save().unwrap();
        let expected = [
            Content::new("UTF8_STRING", b"text".to_vec()),
            Content::new("image/png", vec![0x89, b'P']),
        ];
        assert_eq!(saved, expected);
    }

    /// The owner answers `LENGTH` as one 32-bit `INTEGER`.
    #[test]
    fn a_save_keeps_the_type_and_format_of_each_reply() {
        let mut asked = 0;
        let connection = fake_server::serve(move |request, atoms| match request.opcode {
            CONVERT_SELECTION => {
                let (clipboard, target, into) = (request.word(1), request.word(2), request.word(3));
                asked = target;
                selection_notify(REQUESTOR, clipboard, target, into)
            }
            GET_PROPERTY => {
                if asked == atoms.get("TARGETS") {
                    let listed = [atoms.get("TARGETS"), atoms.get("LENGTH")];
                    let value = fake_server::words(&listed);
                    fake_server::property(request.sequence, proto::ATOM, 32, &value)
                } else {
                    let integer = atoms.get("INTEGER");
                    fake_server::property(request.sequence, integer, 32, &fake_server::words(&[4]))
                }
            }
            GET_ATOM_NAME => atoms.name_reply(request.sequence, request.word(0)),
            _ => Vec::new(),
        });
        let mut clipboard = clipboard_on(connection);
        let saved = clipboard.save().unwrap();
        assert_eq!(saved, [Content::new("LENGTH", vec![4, 0, 0, 0])]);
        let mut shared = lock(&clipboard.connection);
        let length = shared.atom("LENGTH").unwrap();
        let kind = shared.atom("INTEGER").unwrap();
        assert_eq!(clipboard.forms, [(length, Form { kind, format: 32 })]);
    }

    /// The (type, format, item count) of each property the owner wrote.
    type Written = Arc<Mutex<Vec<(u32, u8, u32)>>>;

    fn owner(contents: &[Content]) -> (Owner, Written) {
        let written = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&written);
        let connection = fake_server::serve(move |request, _| match request.opcode {
            CHANGE_PROPERTY => {
                let change = (request.word(2), request.body[12], request.word(4));
                log.lock().unwrap().push(change);
                Vec::new()
            }
            GET_INPUT_FOCUS => fake_server::reply(request.sequence, 0, &[], &[]),
            _ => Vec::new(),
        });
        (
            Owner::new(connection, contents, Vec::new()).unwrap(),
            written,
        )
    }

    fn request_for(owner: &mut Owner, target: &str) -> SelectionRequest {
        SelectionRequest {
            time: 0,
            requestor: REQUESTOR,
            selection: owner.clipboard,
            target: owner.connection.atom(target).unwrap(),
            property: PROPERTY,
        }
    }

    #[test]
    fn data_too_long_for_one_request_goes_in_pieces() {
        let contents = [Content::png(vec![7; 300_000])];
        let (mut owner, written) = owner(&contents);
        let request = request_for(&mut owner, "image/png");
        assert_eq!(owner.answer(&contents, &request).unwrap(), Answer::Started);
        let ended: Vec<bool> = (0..7)
            .map(|_| owner.next_piece(&contents, REQUESTOR, PROPERTY).unwrap())
            .collect();
        assert_eq!(ended, [false, false, false, false, false, false, true]);
        assert!(owner.transfers.is_empty());
        owner.connection.sync().unwrap();

        let (incr, png) = (owner.incr, request.target);
        let piece = u32::try_from(owner.connection.max_request_bytes() / 16 * 4).unwrap();
        let mut expected = vec![(incr, 32, 1)];
        expected.extend([(png, 8, piece); 4]);
        expected.extend([(png, 8, 300_000 - 4 * piece), (png, 8, 0)]);
        assert_eq!(*written.lock().unwrap(), expected);
    }

    /// Two transfers to one window: the first stalls, the second ends.
    #[test]
    fn an_owner_stops_watching_a_requestor_once_its_last_transfer_ends() {
        let selected = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&selected);
        let connection = fake_server::serve(move |request, _| match request.opcode {
            CHANGE_WINDOW_ATTRIBUTES => {
                log.lock().unwrap().push((request.word(0), request.word(2)));
                Vec::new()
            }
            GET_INPUT_FOCUS => fake_server::reply(request.sequence, 0, &[], &[]),
            _ => Vec::new(),
        });
        let contents = [Content::png(vec![7; 300_000])];
        let mut owner = Owner::new(connection, &contents, Vec::new()).unwrap();
        let first = request_for(&mut owner, "image/png");
        let second = SelectionRequest {
            property: PROPERTY + 1,
            ..first
        };
        owner.answer(&contents, &first).unwrap();
        owner.answer(&contents, &second).unwrap();
        owner.transfers[0].deadline = Instant::now();
        owner.drop_stalled();
        owner.connection.sync().unwrap();
        let watched = (REQUESTOR, event_mask::PROPERTY_CHANGE);
        assert_eq!(*selected.lock().unwrap(), [watched, watched]);

        for _ in 0..7 {
            owner
                .next_piece(&contents, REQUESTOR, PROPERTY + 1)
                .unwrap();
        }
        assert!(owner.transfers.is_empty());
        owner.connection.sync().unwrap();
        assert_eq!(
            *selected.lock().unwrap(),
            [watched, watched, (REQUESTOR, 0)]
        );
    }

    /// An owner whose contents were saved as 32-bit `INTEGER`s.
    fn integer_owner(contents: &[Content]) -> (Owner, Written, SelectionRequest, u32) {
        let (mut owner, written) = owner(contents);
        let request = request_for(&mut owner, "LENGTH");
        let kind = owner.connection.atom("INTEGER").unwrap();
        owner.forms = vec![(request.target, Form { kind, format: 32 })];
        (owner, written, request, kind)
    }

    #[test]
    fn a_restored_target_goes_as_the_type_and_format_it_was_saved_as() {
        let contents = [Content::new("LENGTH", vec![4, 0, 0, 0])];
        let (mut owner, written, request, integer) = integer_owner(&contents);
        assert_eq!(owner.answer(&contents, &request).unwrap(), Answer::Sent);
        assert_eq!(*written.lock().unwrap(), [(integer, 32, 1)]);
    }

    #[test]
    fn pieces_of_32_bit_data_split_no_item() {
        let contents = [Content::new("LENGTH", vec![1; 300_000])];
        let (mut owner, written, request, integer) = integer_owner(&contents);
        assert_eq!(owner.answer(&contents, &request).unwrap(), Answer::Started);
        for _ in 0..7 {
            owner.next_piece(&contents, REQUESTOR, PROPERTY).unwrap();
        }
        owner.connection.sync().unwrap();
        let written = written.lock().unwrap();
        let pieces = &written[1..];
        assert!(
            pieces
                .iter()
                .all(|&(kind, format, _)| (kind, format) == (integer, 32))
        );
        let items: u32 = pieces.iter().map(|&(_, _, items)| items).sum();
        assert_eq!(items, 300_000 / 4);
    }

    #[test]
    fn an_owner_that_lost_the_clipboard_finishes_its_transfers() {
        let contents = [Content::png(vec![7; 300_000])];
        let (mut owner, _) = owner(&contents);
        let request = request_for(&mut owner, "image/png");
        owner.answer(&contents, &request).unwrap();
        let clipboard = owner.clipboard;
        owner.handle(
            Event::SelectionClear {
                selection: clipboard,
            },
            &contents,
        );
        assert!(!owner.done());
        owner.transfers.clear();
        assert!(owner.done());
    }

    #[test]
    fn restored_text_goes_by_each_name_once_and_a_saved_name_by_its_own_content() {
        let contents = [
            Content::text("text"),
            Content::new("UTF8_STRING", b"text".to_vec()),
            Content::new("image/png", vec![1]),
        ];
        let (mut owner, _) = owner(&contents);
        let names = [TEXT_MIME, "text/plain", "UTF8_STRING", "image/png"];
        let atoms: Vec<u32> = names
            .iter()
            .map(|name| owner.connection.atom(name).unwrap())
            .collect();
        let expected = [(atoms[0], 0), (atoms[1], 0), (atoms[2], 1), (atoms[3], 2)];
        assert_eq!(owner.offered, expected);
    }

    /// A clipboard whose connections, the owner thread's too, reach one selection server.
    fn on_selection_server(name: &str) -> (X11Clipboard, Settings) {
        let settings = fake_server::selection_server(name);
        let connection = Connection::open(&settings).unwrap();
        let clipboard = X11Clipboard::new(Arc::new(Mutex::new(connection)), settings.clone());
        (clipboard, settings)
    }

    fn owner_of_clipboard(clipboard: &X11Clipboard) -> u32 {
        let mut connection = lock(&clipboard.connection);
        let selection = connection.atom("CLIPBOARD").unwrap();
        let reply = connection
            .call(proto::get_selection_owner(selection))
            .unwrap();
        proto::read_selection_owner(&reply).unwrap()
    }

    #[test]
    fn an_empty_restore_leaves_the_clipboard_without_an_owner_and_ends_the_owner_thread() {
        let (mut clipboard, _) = on_selection_server("clear");
        clipboard.write(Content::text("secret")).unwrap();
        assert_ne!(owner_of_clipboard(&clipboard), proto::NONE);
        let keeper = clipboard.keeper().unwrap();
        clipboard.restore(Vec::new()).unwrap();
        assert_eq!(owner_of_clipboard(&clipboard), proto::NONE);
        assert!(keeper(Some(timing::SELECTION_REPLY)));
    }

    #[test]
    fn a_keeper_with_a_limit_gives_up_while_letme_owns_the_clipboard_and_can_wait_again() {
        let (mut clipboard, settings) = on_selection_server("keep");
        clipboard.write(Content::text("kept")).unwrap();
        assert!(!clipboard.keeper().unwrap()(Some(
            timing::SILENT_SERVER_REPLY
        )));
        assert!(!clipboard.keeper().unwrap()(Some(
            timing::SILENT_SERVER_REPLY
        )));
        let other = Connection::open(&settings).unwrap();
        let mut other = X11Clipboard::new(Arc::new(Mutex::new(other)), settings);
        other.write(Content::text("taken")).unwrap();
        assert!(clipboard.keeper().unwrap()(Some(timing::SELECTION_REPLY)));
    }

    /// The owner answers each request late: first the refusal of an earlier `TARGETS` request
    /// that timed out, then this one's answer.
    #[test]
    fn a_late_answer_to_an_earlier_request_is_not_taken_for_this_one() {
        let mut connection = fake_server::serve(|request, atoms| match request.opcode {
            CONVERT_SELECTION => {
                let (clipboard, target, into) = (request.word(1), request.word(2), request.word(3));
                let mut out = selection_notify(REQUESTOR, clipboard, atoms.get("TARGETS"), 0);
                out.extend(selection_notify(REQUESTOR, clipboard, target, into));
                out
            }
            GET_PROPERTY => {
                let kind = atoms.get("UTF8_STRING");
                fake_server::property(request.sequence, kind, 8, b"the text")
            }
            _ => Vec::new(),
        });
        let target = connection.atom("UTF8_STRING").unwrap();
        let reply = convert(&mut connection, REQUESTOR, target)
            .unwrap()
            .unwrap();
        assert_eq!(reply.value, b"the text");
    }
}
