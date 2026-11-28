//! The `Clipboard` portal works on a remote desktop session, asked for before `Start`. `letme`
//! offers its types with `SetSelection`; when an app pastes, the portal sends
//! `SelectionTransfer`, and a thread writes the data into the descriptor `SelectionWrite` gives.
//! `SelectionOwnerChanged` says which types the clipboard holds, and whether `letme` owns it.
//! The data lasts only while the session does.

use std::io;
use std::mem;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use super::bus::unreadable;
use super::remote_desktop::Link;
use super::{CLIPBOARD, PORTAL, PORTAL_PATH};
use crate::backend::paste_wait::wait_for_paste;
use crate::backend::pipe;
use crate::backend::sync::{Ended, Ending, ending, lock, tell};
use crate::backend::{Clipboard, Keeper, timing};
use crate::proto::dbus::{Message, Rule, Value};
use crate::proto::mime::{content_for, names, offered};
use crate::{Content, Error, ProtocolError, Result, TEXT_MIME};

const SESSION: &str = "org.freedesktop.portal.Session";
/// The error every failed `SelectionRead` gives on GNOME, whether the clipboard is empty or the
/// owner failed: the GNOME portal does not pass on why.
const FAILED: &str = "org.freedesktop.portal.Error.Failed";
/// What `letme` offers before it lets go of the clipboard. Mutter's clipboard manager keeps a copy
/// of text and images and puts it back once the owner lets go, but drops the copy for an owner
/// that offers neither.
const NOTHING: &str = "application/x-letme-nothing";

pub(crate) struct PortalClipboard {
    link: Arc<Link>,
    state: Arc<Mutex<State>>,
    /// When the paste keys can have gone out after the last [`Clipboard::write`], and the time
    /// of each read since.
    written: Option<(Instant, Receiver<Instant>)>,
    /// The end of what the last [`Clipboard::write`] put on the clipboard.
    owned_ended: Option<Ended>,
}

#[derive(Default)]
struct State {
    owned: Option<Owned>,
    /// The types the clipboard holds, once the portal said; empty when it is empty.
    offered: Option<Vec<String>>,
    closed: bool,
}

/// What `letme` put on the clipboard.
struct Owned {
    contents: Vec<Content>,
    fetched: Sender<Instant>,
    /// The portal said `letme` owns the clipboard. Until it does, a signal that another client
    /// owns it is from before `SetSelection`.
    confirmed: bool,
    #[expect(dead_code, reason = "held for its drop, which ends the keeper's wait")]
    ending: Ending,
}

/// Asks for the clipboard on a session that has not started, and subscribes to the signals.
/// The portal sends them only after `Start`.
pub(super) fn request(link: &Link) -> Result<Receiver<Message>> {
    let (events, receiver) = mpsc::channel();
    let bus = link.bus();
    for member in ["SelectionOwnerChanged", "SelectionTransfer"] {
        let rule = Rule::signal(PORTAL, Some(PORTAL_PATH), CLIPBOARD, Some(member));
        bus.subscribe(rule, Some(PORTAL), events.clone())?;
    }
    let closed = Rule::signal(PORTAL, Some(link.handle()), SESSION, Some("Closed"));
    bus.subscribe(closed, Some(PORTAL), events)?;
    let call = clipboard_call(
        "RequestClipboard",
        vec![link.session(), Value::dict(Vec::new())],
    );
    bus.call(&call, timing::BUS_REPLY)?;
    Ok(receiver)
}

/// The clipboard of a started session, with the thread that follows its signals.
pub(super) fn start(link: &Arc<Link>, events: Receiver<Message>) -> Result<Box<dyn Clipboard>> {
    let state = Arc::new(Mutex::new(State::default()));
    let watched = Arc::downgrade(link);
    let shared = Arc::clone(&state);
    thread::Builder::new()
        .name("letme-portal-clipboard".to_owned())
        .spawn(move || watch(&watched, &shared, &events))
        .map_err(Error::Thread)?;
    Ok(Box::new(PortalClipboard {
        link: Arc::clone(link),
        state,
        written: None,
        owned_ended: None,
    }))
}

impl PortalClipboard {
    fn own(&mut self, contents: Vec<Content>) -> Result<()> {
        self.check_open()?;
        let mime_types: Vec<&str> = offered(&contents)
            .into_iter()
            .map(|(mime, _)| mime)
            .collect();
        let options = Value::dict(vec![("mime_types", Value::strings(&mime_types))]);
        let (fetched, fetched_receiver) = mpsc::channel();
        let (owned_ending, owned_ended) = ending();
        let owned = Owned {
            contents,
            fetched,
            confirmed: false,
            ending: owned_ending,
        };
        self.set_selection(Some(owned), options)?;
        self.written = Some((timing::deadline(timing::CLIPBOARD_SETTLE), fetched_receiver));
        self.owned_ended = Some(owned_ended);
        Ok(())
    }

    /// `SetSelection` without types lets go of the clipboard; mutter refuses an empty list.
    fn clear(&mut self) -> Result<()> {
        self.check_open()?;
        let nothing = Value::dict(vec![("mime_types", Value::strings(&[NOTHING]))]);
        self.set_selection(None, nothing)?;
        self.written = None;
        self.owned_ended = None;
        self.set_selection(None, Value::dict(Vec::new()))
    }

    /// Offers the types `options` names, served from `owned`. The portal keeps the selection it
    /// had when `SetSelection` fails, and `letme` keeps serving it.
    fn set_selection(&self, owned: Option<Owned>, options: Value) -> Result<()> {
        let previous = mem::replace(&mut lock(&self.state).owned, owned);
        let call = clipboard_call("SetSelection", vec![self.link.session(), options]);
        let set = self.link.bus().call(&call, timing::BUS_REPLY);
        if set.is_err() {
            let mut state = lock(&self.state);
            if !state.closed {
                state.owned = previous;
            }
        }
        set.map(drop)
    }

    fn check_open(&self) -> Result<()> {
        if lock(&self.state).closed {
            let message = "the remote desktop session ended";
            return Err(Error::Disconnected(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                message,
            )));
        }
        Ok(())
    }

    /// What the clipboard holds: `letme`'s own contents, or the types another client offers.
    /// `None` for the types when the portal has not said yet.
    fn held(&self) -> Held {
        let state = lock(&self.state);
        match (&state.owned, &state.offered) {
            (Some(owned), _) => Held::Own(owned.contents.clone()),
            (None, Some(offered)) => Held::Other(Some(offered.clone())),
            (None, None) => Held::Other(None),
        }
    }

    /// The data for `mime`; `None` when the owner gives none.
    fn receive(&self, mime: &str) -> Result<Option<Vec<u8>>> {
        let call = clipboard_call(
            "SelectionRead",
            vec![self.link.session(), Value::string(mime)],
        );
        let mut reply = self.link.bus().call_for_reply(&call, timing::BUS_REPLY)?;
        match reply.error_name() {
            Some(FAILED) => return Ok(None),
            Some(name) => {
                let message = format!("SelectionRead failed: {name}");
                return Err(Error::Protocol(ProtocolError::new(message)));
            }
            None => {}
        }
        let argument = reply.message.arg(0).cloned().ok_or_else(unreadable)?;
        let fd = reply.take_fd(&argument).ok_or_else(unreadable)?;
        pipe::read_data(fd).map(Some)
    }

    /// The first of the names for `mime` that gives data. Types not offered give none, so
    /// without the list each name is tried.
    fn read_any(&self, mime: &str, offered: Option<&[String]>) -> Result<Option<Vec<u8>>> {
        for name in names(mime) {
            if offered.is_some_and(|offered| !offered.iter().any(|known| known == name)) {
                continue;
            }
            if let Some(data) = self.receive(name)?.filter(|data| !data.is_empty()) {
                return Ok(Some(data));
            }
        }
        Ok(None)
    }
}

enum Held {
    Own(Vec<Content>),
    Other(Option<Vec<String>>),
}

impl Clipboard for PortalClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        self.own(vec![content])
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        self.check_open()?;
        match self.held() {
            Held::Own(contents) => Ok(own_data(&contents, mime)),
            Held::Other(offered) => self.read_any(mime, offered.as_deref()),
        }
    }

    fn save(&mut self) -> Result<Vec<Content>> {
        self.check_open()?;
        let offered = match self.held() {
            Held::Own(contents) => return Ok(contents),
            Held::Other(Some(offered)) => offered,
            Held::Other(None) => {
                let text = self.read_any(TEXT_MIME, None)?;
                return Ok(text
                    .map(|data| Content::new(TEXT_MIME, data))
                    .into_iter()
                    .collect());
            }
        };
        let mut saved = Vec::new();
        for name in offered {
            match self.receive(&name) {
                Ok(Some(data)) => saved.push(Content::new(name, data)),
                Err(Error::Disconnected(error)) => return Err(Error::Disconnected(error)),
                Ok(None) | Err(_) => {}
            }
        }
        Ok(saved)
    }

    fn restore(&mut self, saved: Vec<Content>) -> Result<()> {
        if saved.is_empty() {
            return self.clear();
        }
        self.own(saved)
    }

    /// Waits for a read that starts once the paste keys can have gone out, then until reads stop
    /// for [`timing::PASTE_LINGER`].
    fn wait_for_reader(&mut self, timeout: Duration) {
        if let Some((keys_sent, fetched)) = &self.written {
            wait_for_paste(*keys_sent, fetched, timeout);
        }
    }

    /// Waits until another client owns the clipboard or the session ends. The session lasts
    /// while the keeper runs, because the data lasts only as long.
    fn keeper(&mut self) -> Option<Keeper> {
        let owned_ended = self.owned_ended.clone()?;
        let link = Arc::clone(&self.link);
        Some(Box::new(move |timeout| {
            let ended = owned_ended.wait(timeout);
            drop(link);
            ended
        }))
    }
}

/// The thread that follows the clipboard's signals until the session or the bus ends.
fn watch(link: &Weak<Link>, state: &Mutex<State>, events: &Receiver<Message>) {
    letme_sys::block_sigpipe();
    while let Ok(event) = events.recv() {
        let Some(link) = link.upgrade() else {
            return;
        };
        let closed = event.member.as_deref() == Some("Closed");
        if !closed && event.arg(0).and_then(Value::as_str) != Some(link.handle()) {
            continue;
        }
        match event.member.as_deref() {
            Some("SelectionOwnerChanged") => owner_changed(state, event.arg(1)),
            Some("SelectionTransfer") => transfer(&link, state, &event),
            Some("Closed") => break,
            Some(_) | None => {}
        }
    }
    let mut state = lock(state);
    state.closed = true;
    state.owned = None;
}

fn owner_changed(state: &Mutex<State>, options: Option<&Value>) {
    let mime_types = options
        .and_then(|options| options.get("mime_types"))
        .and_then(Value::as_strings)
        .map(|types| types.into_iter().map(str::to_owned).collect());
    let is_owner = options
        .and_then(|options| options.get("session_is_owner"))
        .and_then(Value::as_bool)
        == Some(true);
    let mut state = lock(state);
    state.offered = Some(mime_types.unwrap_or_default());
    if is_owner {
        if let Some(owned) = &mut state.owned {
            owned.confirmed = true;
        }
    } else if state.owned.as_ref().is_some_and(|owned| owned.confirmed) {
        state.owned = None;
    }
}

/// Writes the data an app asked for, and tells the portal whether it all went.
fn transfer(link: &Link, state: &Mutex<State>, event: &Message) {
    let (Some(mime), Some(serial)) = (
        event.arg(1).and_then(Value::as_str),
        event.arg(2).and_then(Value::as_u32),
    ) else {
        return;
    };
    let read = Instant::now();
    let wanted = lock(state).owned.as_ref().and_then(|owned| {
        let data = own_data(&owned.contents, mime)?;
        Some((data, owned.fetched.clone()))
    });
    let sent = wanted.as_ref().is_some_and(|(data, _)| {
        let write = clipboard_call(
            "SelectionWrite",
            vec![link.session(), Value::Uint32(serial)],
        );
        let fd = link
            .bus()
            .call(&write, timing::BUS_REPLY)
            .ok()
            .and_then(|mut reply| {
                let argument = reply.message.arg(0).cloned()?;
                reply.take_fd(&argument)
            });
        fd.is_some_and(|fd| pipe::send_data(fd, data))
    });
    let done = clipboard_call(
        "SelectionWriteDone",
        vec![link.session(), Value::Uint32(serial), Value::Bool(sent)],
    );
    let _portal_gone = link.bus().call(&done, timing::BUS_REPLY);
    if let Some((_, fetched)) = wanted.filter(|_| sent) {
        tell(&fetched, read);
    }
}

/// The data of `contents` an app gets for `mime`.
fn own_data(contents: &[Content], mime: &str) -> Option<Vec<u8>> {
    content_for(contents, mime).map(|content| content.data().to_vec())
}

fn clipboard_call(method: &str, arguments: Vec<Value>) -> Message {
    Message::method_call(PORTAL, PORTAL_PATH, CLIPBOARD, method, arguments)
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::time::Instant;

    use super::super::fake_bus::{self, End, Log, Portal};
    use super::super::{Wants, remote_desktop};
    use super::*;

    const CLIPBOARD_ONLY: Wants = Wants {
        input: false,
        clipboard: true,
    };

    fn clipboard(portal: Portal) -> (Box<dyn Clipboard>, Box<dyn Send>, Log) {
        let (bus, log) = fake_bus::serve(fake_bus::portal(portal));
        let started = remote_desktop::start(bus, &fake_bus::settings(), CLIPBOARD_ONLY).unwrap();
        (started.clipboard.unwrap(), started.session, log)
    }

    fn write_done(log: &Log) -> Option<Vec<Value>> {
        let done = log.calls("SelectionWriteDone");
        done.first().map(|call| call.body.clone())
    }

    fn returns(keeper: Keeper) -> bool {
        let (kept, ended) = mpsc::channel();
        thread::spawn(move || {
            keeper(None);
            kept.send(()).unwrap();
        });
        ended.recv_timeout(timing::BUS_REPLY).is_ok()
    }

    #[test]
    fn a_write_offers_each_name_of_text_and_serves_the_app_that_pastes() {
        let portal = Portal::default();
        let written = Arc::clone(&portal.written);
        let (mut clipboard, _session, log) = clipboard(portal);
        clipboard.write(Content::text("hi")).unwrap();
        let set = &log.calls("SetSelection")[0];
        let offered = set
            .arg(1)
            .and_then(|options| options.get("mime_types"))
            .unwrap();
        assert_eq!(
            offered.as_strings().unwrap(),
            [TEXT_MIME, "text/plain", "UTF8_STRING"]
        );
        assert!(fake_bus::eventually(&log, |_| write_done(&log).is_some()));
        let done = write_done(&log).unwrap();
        assert_eq!(done[1..], [Value::Uint32(5), Value::Bool(true)]);
        let mut pipe = written.lock().unwrap().pop().unwrap();
        let mut data = String::new();
        pipe.read_to_string(&mut data).unwrap();
        assert_eq!(data, "hi");
    }

    #[test]
    fn reading_what_letme_wrote_needs_no_transfer() {
        let (mut clipboard, _session, log) = clipboard(Portal::default());
        clipboard.write(Content::text("mine")).unwrap();
        assert_eq!(
            clipboard.read(TEXT_MIME).unwrap().as_deref(),
            Some(&b"mine"[..])
        );
        assert_eq!(clipboard.save().unwrap(), [Content::text("mine")]);
        assert!(log.calls("SelectionRead").is_empty());
    }

    #[test]
    fn a_read_gives_what_the_owner_writes_under_another_name_for_text() {
        let portal = Portal {
            clipboard: b"from the app",
            ..Portal::default()
        };
        let (mut clipboard, _session, _log) = clipboard(portal);
        let read = clipboard.read(TEXT_MIME).unwrap();
        assert_eq!(read.as_deref(), Some(&b"from the app"[..]));
        assert_eq!(clipboard.read("image/png").unwrap(), None);
    }

    #[test]
    fn an_owner_that_never_answers_is_no_answer_and_the_session_stays_open() {
        let portal = Portal {
            silent_owner: true,
            ..Portal::default()
        };
        let (mut clipboard, _session, _log) = clipboard(portal);
        let result = clipboard.read(TEXT_MIME);
        assert!(matches!(result, Err(Error::NoAnswer)), "{result:?}");
        clipboard.write(Content::text("mine")).unwrap();
        assert_eq!(
            clipboard.read(TEXT_MIME).unwrap().as_deref(),
            Some(&b"mine"[..])
        );
    }

    #[test]
    fn the_keeper_returns_once_another_app_owns_the_clipboard() {
        let portal = Portal {
            taken_after_transfer: true,
            ..Portal::default()
        };
        let (mut clipboard, _session, _log) = clipboard(portal);
        clipboard.write(Content::text("kept")).unwrap();
        assert!(returns(clipboard.keeper().unwrap()));
    }

    #[test]
    fn the_keeper_returns_once_the_bus_ends_without_closing_the_session() {
        let portal = Portal {
            end: End::HangUpAfterTransfer,
            ..Portal::default()
        };
        let (mut clipboard, _session, _log) = clipboard(portal);
        clipboard.write(Content::text("kept")).unwrap();
        assert!(returns(clipboard.keeper().unwrap()));
        assert!(matches!(
            clipboard.read(TEXT_MIME),
            Err(Error::Disconnected(_))
        ));
    }

    #[test]
    fn a_keeper_with_a_limit_gives_up_while_letme_owns_the_clipboard_and_can_wait_again() {
        let (mut clipboard, _session, _log) = clipboard(Portal::default());
        clipboard.write(Content::text("kept")).unwrap();
        assert!(!clipboard.keeper().unwrap()(Some(
            timing::SILENT_SERVER_REPLY
        )));
        assert!(!clipboard.keeper().unwrap()(Some(
            timing::SILENT_SERVER_REPLY
        )));
    }

    #[test]
    fn a_keeper_returns_once_letme_empties_the_clipboard() {
        let (mut clipboard, _session, _log) = clipboard(Portal::default());
        clipboard.write(Content::text("secret")).unwrap();
        let keeper = clipboard.keeper().unwrap();
        clipboard.restore(Vec::new()).unwrap();
        assert!(keeper(Some(timing::BUS_REPLY)));
    }

    #[test]
    fn a_failed_restore_keeps_what_letme_put_on_the_clipboard() {
        let portal = Portal {
            selections: Some(1),
            ..Portal::default()
        };
        let (mut clipboard, _session, _log) = clipboard(portal);
        clipboard.write(Content::text("pasted")).unwrap();
        clipboard.restore(vec![Content::text("saved")]).unwrap_err();
        assert_eq!(
            clipboard.read(TEXT_MIME).unwrap().as_deref(),
            Some(&b"pasted"[..])
        );
    }

    #[test]
    fn restoring_an_empty_clipboard_lets_go_of_it_and_leaves_nothing_to_keep() {
        let (mut clipboard, _session, log) = clipboard(Portal::default());
        clipboard.write(Content::text("pasted")).unwrap();
        clipboard.restore(Vec::new()).unwrap();
        assert!(clipboard.keeper().is_none());
        assert_eq!(clipboard.read(TEXT_MIME).unwrap(), None);
        let set = log.calls("SetSelection");
        let offered: Vec<_> = set
            .iter()
            .map(|call| {
                call.arg(1)
                    .and_then(|options| options.get("mime_types"))
                    .and_then(Value::as_strings)
            })
            .collect();
        let text = vec![TEXT_MIME, "text/plain", "UTF8_STRING"];
        assert_eq!(offered, [Some(text), Some(vec![NOTHING]), None]);
    }

    #[test]
    fn a_closed_session_is_disconnected() {
        let portal = Portal {
            end: End::ClosedAfterStart,
            ..Portal::default()
        };
        let (mut clipboard, _session, _log) = clipboard(portal);
        let deadline = timing::deadline(timing::BUS_REPLY);
        let mut disconnected = false;
        while !disconnected && Instant::now() < deadline {
            disconnected = matches!(clipboard.read(TEXT_MIME), Err(Error::Disconnected(_)));
            thread::yield_now();
        }
        assert!(disconnected);
    }
}
