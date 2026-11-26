//! On X11 the owner of `CLIPBOARD` keeps the data and sends it to each app that asks. `letme`
//! owns it from a thread with its own connection, which answers until another app takes over.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use super::{Connection, Settings, Shared, lock};
use crate::backend::{Clipboard, timing};
use crate::proto::x11::{self as proto, Event, SelectionRequest, event_mask};
use crate::{Content, Error, ProtocolError, Result, TEXT_MIME};

pub(crate) struct X11Clipboard {
    connection: Shared,
    settings: Settings,
    /// The window that receives what [`Clipboard::read`] asks for, made on first use.
    requestor: Option<u32>,
    /// The requestor window, each time an app fetches what this process owns.
    fetched: Option<Receiver<u32>>,
}

impl X11Clipboard {
    pub(crate) fn new(connection: Shared, settings: Settings) -> Self {
        Self {
            connection,
            settings,
            requestor: None,
            fetched: None,
        }
    }
}

impl Clipboard for X11Clipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        let (owned, owned_receiver) = mpsc::channel();
        let (fetched, fetched_receiver) = mpsc::channel();
        let settings = self.settings.clone();
        thread::Builder::new()
            .name("letme-clipboard".to_owned())
            .spawn(move || serve(&settings, &content, &owned, &fetched))
            .map_err(Error::Thread)?;
        owned_receiver
            .recv()
            .unwrap_or_else(|_thread_ended| Err(not_owned()))?;
        self.fetched = Some(fetched_receiver);
        Ok(())
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        let mut connection = lock(&self.connection);
        let requestor = if let Some(window) = self.requestor {
            window
        } else {
            let window = connection.new_id()?;
            let root = connection.root();
            let mask = event_mask::PROPERTY_CHANGE;
            connection.send(proto::create_input_window(window, root, mask))?;
            *self.requestor.insert(window)
        };
        read_selection(&mut connection, requestor, mime)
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
}

/// Asks the owner which types it offers first: some owners, `xclip` among them, send their data
/// for any type asked for.
fn read_selection(
    connection: &mut Connection,
    requestor: u32,
    mime: &str,
) -> Result<Option<Vec<u8>>> {
    let target = connection.atom(target_name(mime))?;
    let targets = connection.atom("TARGETS")?;
    if let Some(offered) = convert(connection, requestor, targets)? {
        let offered = proto::Property {
            kind: proto::ATOM,
            format: 32,
            value: offered,
        };
        if !offered.words().contains(&target) {
            return Ok(None);
        }
    }
    convert(connection, requestor, target)
}

/// The clipboard's data as `target`, or `None` when the owner refuses or nobody owns it. An
/// answer to an earlier request, late after it timed out, is not this one's.
fn convert(connection: &mut Connection, requestor: u32, target: u32) -> Result<Option<Vec<u8>>> {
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
            None => return Err(no_answer()),
        }
    };
    if answered == proto::NONE {
        return Ok(None);
    }
    let value = connection.property(requestor, property, true)?;
    if value.kind == connection.atom("INCR")? {
        return read_incremental(connection, requestor, property).map(Some);
    }
    Ok(Some(value.value))
}

/// Data too large for one request comes in pieces: the owner writes the next piece each time the
/// requestor deletes the last one, and ends with an empty piece.
fn read_incremental(connection: &mut Connection, requestor: u32, property: u32) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    loop {
        let deadline = timing::deadline(timing::SELECTION_REPLY);
        match connection.next_event(Some(deadline))? {
            Some(Event::PropertyNewValue { window, atom })
                if window == requestor && atom == property =>
            {
                let piece = connection.property(requestor, property, true)?.value;
                if piece.is_empty() {
                    return Ok(data);
                }
                data.extend_from_slice(&piece);
            }
            Some(_) => {}
            None => return Err(no_answer()),
        }
    }
}

/// Text goes by its X11 name, `UTF8_STRING`, which every X11 app knows; other types by MIME
/// name.
fn target_name(mime: &str) -> &str {
    if mime == TEXT_MIME {
        "UTF8_STRING"
    } else {
        mime
    }
}

fn not_owned() -> Error {
    Error::Protocol(ProtocolError::new(
        "the X server did not let letme own the clipboard",
    ))
}

fn no_answer() -> Error {
    Error::Protocol(ProtocolError::new(
        "the app that owns the clipboard did not answer",
    ))
}

/// The owner thread. Sends one message on `ready` once it owns the clipboard or failed to, and
/// the requestor window on `fetched` each time an app takes the data.
fn serve(
    settings: &Settings,
    content: &Content,
    ready: &Sender<Result<()>>,
    fetched: &Sender<u32>,
) {
    let mut owner = match Owner::take(settings, content) {
        Ok(owner) => owner,
        Err(error) => {
            tell(ready, Err(error));
            return;
        }
    };
    tell(ready, Ok(()));
    loop {
        match owner.connection.next_event(None) {
            Ok(Some(Event::SelectionRequest(request))) if request.selection == owner.clipboard => {
                if let Ok(true) = owner.answer(content, &request) {
                    tell(fetched, request.requestor);
                }
            }
            Ok(Some(Event::SelectionClear { selection })) if selection == owner.clipboard => return,
            Err(Error::Disconnected(_)) => return,
            Ok(_) | Err(_) => {}
        }
    }
}

/// A send fails only when the receiver is gone, and then no one waits for the message.
fn tell<T>(sender: &Sender<T>, message: T) {
    let _no_one_waits = sender.send(message);
}

struct Owner {
    connection: Connection,
    clipboard: u32,
    targets: u32,
    /// The names this content goes by, as atoms.
    offered: Vec<u32>,
}

impl Owner {
    fn take(settings: &Settings, content: &Content) -> Result<Self> {
        let mut connection = Connection::open(settings)?;
        let clipboard = connection.atom("CLIPBOARD")?;
        let targets = connection.atom("TARGETS")?;
        let mut offered = vec![connection.atom(content.mime())?];
        if content.mime() == TEXT_MIME {
            offered.push(connection.atom("UTF8_STRING")?);
        }
        let window = connection.new_id()?;
        let root = connection.root();
        connection.send(proto::create_input_window(window, root, 0))?;
        connection.send(proto::set_selection_owner(
            window,
            clipboard,
            proto::CURRENT_TIME,
        ))?;
        let reply = connection.call(proto::get_selection_owner(clipboard))?;
        if proto::read_selection_owner(&reply) != Some(window) {
            return Err(not_owned());
        }
        Ok(Self {
            connection,
            clipboard,
            targets,
            offered,
        })
    }

    /// Answers one request: the list of types, the data, or a refusal. `Ok(true)` when it sent
    /// the data.
    fn answer(&mut self, content: &Content, request: &SelectionRequest) -> Result<bool> {
        let property = if request.property == proto::NONE {
            request.target
        } else {
            request.property
        };
        let wants_data = self.offered.contains(&request.target);
        let written = if request.target == self.targets {
            let mut atoms = vec![self.targets];
            atoms.extend_from_slice(&self.offered);
            let value: Vec<u8> = atoms.iter().flat_map(|atom| atom.to_le_bytes()).collect();
            self.write(&proto::ChangeProperty {
                window: request.requestor,
                property,
                kind: proto::ATOM,
                format: 32,
                value: &value,
            })
        } else if wants_data {
            self.write(&proto::ChangeProperty {
                window: request.requestor,
                property,
                kind: request.target,
                format: 8,
                value: content.data(),
            })
        } else {
            false
        };
        let notify = proto::selection_notify(
            request.time,
            request.requestor,
            self.clipboard,
            request.target,
            if written { property } else { proto::NONE },
        );
        self.connection
            .send(proto::send_event(request.requestor, 0, &notify))?;
        self.connection.sync()?;
        Ok(wants_data && written)
    }

    /// `false` when the data is too large for one request. Sending it in pieces (INCR) comes
    /// with the clipboard daemon in stage 2.
    fn write(&mut self, change: &proto::ChangeProperty<'_>) -> bool {
        self.connection.send(proto::change_property(change)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake_server::{self, selection_notify};
    use super::*;

    const GET_PROPERTY: u8 = 20;
    const CONVERT_SELECTION: u8 = 24;
    const REQUESTOR: u32 = 0x0040_0001;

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
        let data = convert(&mut connection, REQUESTOR, target).unwrap();
        assert_eq!(data.as_deref(), Some(&b"the text"[..]));
    }
}
