//! A session bus with one service on the other end of a socket pair. It authenticates, answers
//! the bus's own methods, records every message, and answers the others as a test scripts it.
#![expect(
    clippy::arithmetic_side_effects,
    reason = "test code: a length that overflows fails the test, as it should"
)]

use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread;

use super::Settings;
use super::bus::Bus;
use crate::Persist;
use crate::backend::sync::lock;
use crate::backend::timing;
use crate::proto::dbus::{Kind, Message, PREAMBLE, Value, message_length};

/// The unique name the bus gives `letme`.
pub(crate) const CLIENT: &str = ":1.7";
/// The unique name of the service behind every well-known name.
pub(crate) const SERVICE: &str = ":1.1";

/// Every message `letme` sent so far.
#[derive(Debug, Clone, Default)]
pub(crate) struct Log(Arc<Mutex<Vec<Message>>>);

impl Log {
    pub(crate) fn messages(&self) -> Vec<Message> {
        lock(&self.0).clone()
    }

    /// The calls of `member`, in order.
    pub(crate) fn calls(&self, member: &str) -> Vec<Message> {
        self.messages()
            .into_iter()
            .filter(|message| {
                message.kind == Kind::MethodCall && message.member.as_deref() == Some(member)
            })
            .collect()
    }
}

/// What the service sends; a test's answer uses it.
pub(crate) struct Peer {
    stream: UnixStream,
    serial: Mutex<u32>,
}

impl Peer {
    pub(crate) fn send(&self, message: Message, fds: &[OwnedFd]) {
        self.send_edited(message, fds, |_| {});
    }

    /// Sends `message` with its bytes changed by `edit`, such as into a message `letme` cannot
    /// read.
    pub(crate) fn send_edited(
        &self,
        mut message: Message,
        fds: &[OwnedFd],
        edit: impl FnOnce(&mut [u8]),
    ) {
        message.sender.get_or_insert_with(|| SERVICE.to_owned());
        message.destination.get_or_insert_with(|| CLIENT.to_owned());
        message.unix_fds = u32::try_from(fds.len()).unwrap();
        let mut serial = lock(&self.serial);
        *serial += 1;
        let mut bytes = message.encode(*serial).unwrap();
        edit(&mut bytes);
        let borrowed: Vec<_> = fds.iter().map(AsFd::as_fd).collect();
        let Ok(sent) = letme_sys::send_with_fds(&self.stream, &bytes, &borrowed) else {
            return;
        };
        let _client_gone = (&self.stream).write_all(&bytes[sent..]);
    }

    pub(crate) fn reply(&self, call: &Message, body: Vec<Value>) {
        self.send(Message::method_return(call, body), &[]);
    }

    pub(crate) fn reply_with_fd(&self, call: &Message, fd: OwnedFd) {
        self.send(Message::method_return(call, vec![Value::UnixFd(0)]), &[fd]);
    }

    pub(crate) fn fail(&self, call: &Message, name: &str) {
        self.send(Message::error(call, name, "the test says no"), &[]);
    }

    pub(crate) fn signal(&self, path: &str, interface: &str, member: &str, body: Vec<Value>) {
        self.send(Message::signal(path, interface, member, body), &[]);
    }

    /// Ends the connection, as a bus that goes away does.
    pub(crate) fn hang_up(&self) {
        self.stream.shutdown(std::net::Shutdown::Both).unwrap();
    }
}

const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const CLIPBOARD: &str = "org.freedesktop.portal.Clipboard";
/// The error the GNOME portal gives for every failed call.
const FAILED: &str = "org.freedesktop.portal.Error.Failed";

/// How the fake portal behaves.
#[derive(Debug, Clone)]
pub(crate) struct Portal {
    /// The `Response` code `Start` gives.
    pub(crate) start: u32,
    /// What the other app on the clipboard gives for `text/plain`.
    pub(crate) clipboard: &'static [u8],
    /// The other app keeps each pipe a read gets open and writes nothing to it.
    pub(crate) silent_owner: bool,
    /// The read end of each pipe `letme` wrote the clipboard into.
    pub(crate) written: Arc<Mutex<Vec<std::fs::File>>>,
    /// Another app takes the clipboard once `letme` served a transfer.
    pub(crate) taken_after_transfer: bool,
    /// How many `SetSelection` calls succeed before the rest fail; all of them when `None`.
    pub(crate) selections: Option<usize>,
    pub(crate) end: End,
}

/// How the session ends, other than by `letme`'s `Close`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum End {
    #[default]
    ByLetme,
    /// The portal closes the session right after it starts.
    ClosedAfterStart,
    /// The bus ends once `Start` gave its request, before the `Response`.
    HangUpAtStart,
    /// The bus ends once `letme` served a transfer, without `Closed`.
    HangUpAfterTransfer,
    /// `Start` gives its request, and the user never answers the dialog.
    Unanswered,
}

impl Default for Portal {
    fn default() -> Self {
        Self {
            start: 0,
            clipboard: b"",
            silent_owner: false,
            written: Arc::default(),
            taken_after_transfer: false,
            selections: None,
            end: End::ByLetme,
        }
    }
}

/// A `RemoteDesktop` and `Clipboard` portal, whose user allows the session at once (or as
/// `start` says). When `letme` sets the clipboard, an app reads it as `text/plain`.
pub(crate) fn portal(portal: Portal) -> impl FnMut(&Message, &Peer) + Send + 'static {
    let mut selections = portal.selections;
    let mut held_open = Vec::new();
    move |call, peer| {
        let session = || call.arg(0).cloned().unwrap_or(Value::string(""));
        match call.member.as_deref().unwrap_or("") {
            "CreateSession" => {
                let token = option(call, 0, "session_handle_token");
                let handle = format!("{DESKTOP}/session/1_7/{token}");
                respond(
                    call,
                    peer,
                    0,
                    vec![("session_handle", Value::String(handle))],
                );
            }
            "SelectDevices" => respond(call, peer, 0, Vec::new()),
            "Start" => start(call, peer, &portal),
            "ConnectToEIS" => {
                let (ours, _theirs) = UnixStream::pair().unwrap();
                peer.reply_with_fd(call, OwnedFd::from(ours));
            }
            "SetSelection" if selections == Some(0) => peer.fail(call, FAILED),
            "SetSelection" => {
                selections = selections.map(|left| left - 1);
                set_selection(call, peer);
            }
            "SelectionWrite" => {
                let (reader, writer) = letme_sys::pipe().unwrap();
                lock(&portal.written).push(reader);
                peer.reply_with_fd(call, OwnedFd::from(writer));
            }
            "SelectionRead" => {
                let (reader, mut writer) = letme_sys::pipe().unwrap();
                if portal.silent_owner {
                    held_open.push(writer);
                } else if call.arg(1).and_then(Value::as_str) == Some("text/plain") {
                    writer.write_all(portal.clipboard).unwrap();
                }
                peer.reply_with_fd(call, OwnedFd::from(reader));
            }
            "SelectionWriteDone" => {
                peer.reply(call, Vec::new());
                if portal.taken_after_transfer {
                    let options = Value::dict(vec![
                        ("mime_types", Value::strings(&["text/plain"])),
                        ("session_is_owner", Value::Bool(false)),
                    ]);
                    let body = vec![session(), options];
                    peer.signal(DESKTOP, CLIPBOARD, "SelectionOwnerChanged", body);
                }
                if portal.end == End::HangUpAfterTransfer {
                    peer.hang_up();
                }
            }
            "Close" => {}
            _ => peer.reply(call, Vec::new()),
        }
    }
}

fn start(call: &Message, peer: &Peer, portal: &Portal) {
    if matches!(portal.end, End::HangUpAtStart | End::Unanswered) {
        peer.reply(call, vec![Value::ObjectPath(request_handle(call))]);
        if portal.end == End::HangUpAtStart {
            peer.hang_up();
        }
        return;
    }
    let results = vec![
        ("devices", Value::Uint32(3)),
        ("clipboard_enabled", Value::Bool(true)),
        ("restore_token", Value::string("new-token")),
    ];
    respond(call, peer, portal.start, results);
    if portal.end == End::ClosedAfterStart {
        let handle = call.arg(0).and_then(Value::as_str).unwrap_or("/");
        let closed = vec![Value::dict(Vec::new())];
        peer.signal(handle, "org.freedesktop.portal.Session", "Closed", closed);
    }
}

/// `letme` owns the clipboard, and an app pastes it as `text/plain`. As on GNOME, no types let go
/// of the clipboard, and an empty list of them fails.
fn set_selection(call: &Message, peer: &Peer) {
    let session = call.arg(0).cloned().unwrap();
    let mime_types = call
        .arg(1)
        .and_then(|options| options.get("mime_types"))
        .cloned();
    let owner_changed = |types: Value, is_owner: bool| {
        let options = Value::dict(vec![
            ("mime_types", types),
            ("session_is_owner", Value::Bool(is_owner)),
        ]);
        let body = vec![session.clone(), options];
        peer.signal(DESKTOP, CLIPBOARD, "SelectionOwnerChanged", body);
    };
    match mime_types {
        Some(types) if types.items().unwrap().is_empty() => peer.fail(call, FAILED),
        Some(types) => {
            peer.reply(call, Vec::new());
            owner_changed(types, true);
            let transfer = vec![
                session.clone(),
                Value::string("text/plain"),
                Value::Uint32(5),
            ];
            peer.signal(DESKTOP, CLIPBOARD, "SelectionTransfer", transfer);
        }
        None => {
            peer.reply(call, Vec::new());
            owner_changed(Value::strings(&[]), false);
        }
    }
}

/// The string option `key` of the options at argument `index`.
fn option(call: &Message, index: usize, key: &str) -> String {
    let options = call.arg(index).unwrap();
    options.get(key).and_then(Value::as_str).unwrap().to_owned()
}

/// Answers a request call with its handle, then sends its `Response`.
fn respond(call: &Message, peer: &Peer, code: u32, results: Vec<(&str, Value)>) {
    let handle = request_handle(call);
    peer.reply(call, vec![Value::ObjectPath(handle.clone())]);
    let body = vec![Value::Uint32(code), Value::dict(results)];
    peer.signal(&handle, "org.freedesktop.portal.Request", "Response", body);
}

/// The `Request` object a request call names with the token in its options.
fn request_handle(call: &Message) -> String {
    let options = call.body.len() - 1;
    let token = option(call, options, "handle_token");
    format!("{DESKTOP}/request/1_7/{token}")
}

/// Settings with `letme`'s defaults, no token file and no bus to connect to.
pub(crate) fn settings() -> Settings {
    Settings {
        address: Vec::new(),
        token_file: None,
        script_dir: None,
        app_name: "letme".to_owned(),
        persist: Persist::UntilRevoked,
        dialog: timing::PORTAL_DIALOG,
        focus_wait: timing::FOCUS_WAIT,
    }
}

/// Waits until `done` holds for what the service received; a message `letme` sends without
/// waiting for an answer arrives a little later.
pub(crate) fn eventually(log: &Log, done: impl Fn(&[Message]) -> bool) -> bool {
    let deadline = timing::deadline(timing::BUS_REPLY);
    while std::time::Instant::now() < deadline {
        if done(&log.messages()) {
            return true;
        }
        thread::yield_now();
    }
    false
}

/// A bus whose service answers each call with `answer`.
pub(crate) fn serve(answer: impl FnMut(&Message, &Peer) + Send + 'static) -> (Bus, Log) {
    let (client, server) = UnixStream::pair().unwrap();
    let log = Log::default();
    let recorder = log.clone();
    thread::spawn(move || run(&server, &recorder, answer));
    let bus = Bus::over(client, timing::BUS_REPLY).unwrap();
    (bus, log)
}

fn run(stream: &UnixStream, log: &Log, mut answer: impl FnMut(&Message, &Peer)) {
    if !authenticate(stream) {
        return;
    }
    let peer = Peer {
        stream: stream.try_clone().unwrap(),
        serial: Mutex::new(0),
    };
    let mut buffer = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        while let Some(message) = next(&mut buffer) {
            lock(&log.0).push(message.clone());
            if !answer_bus(&message, &peer) {
                answer(&message, &peer);
            }
        }
        match (&*stream).read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
        }
    }
}

/// The exchange `letme` starts: an empty identity, then descriptor passing.
fn authenticate(mut stream: &UnixStream) -> bool {
    let answers: [(&[u8], &[u8]); 4] = [
        (b"\0AUTH EXTERNAL\r\n", b"DATA\r\n"),
        (b"DATA\r\n", b"OK 0123456789abcdef0123456789abcdef\r\n"),
        (b"NEGOTIATE_UNIX_FD\r\n", b"AGREE_UNIX_FD\r\n"),
        (b"BEGIN\r\n", b""),
    ];
    for (expected, answer) in answers {
        let mut line = vec![0; expected.len()];
        if stream.read_exact(&mut line).is_err() || line != expected {
            return false;
        }
        stream.write_all(answer).unwrap();
    }
    true
}

fn next(buffer: &mut Vec<u8>) -> Option<Message> {
    let length = message_length(buffer.get(..PREAMBLE)?)?;
    let bytes: Vec<u8> = buffer.get(..length)?.to_vec();
    buffer.drain(..length);
    Message::decode(&bytes)
}

/// Answers the bus's own methods; `false` for any other message.
fn answer_bus(message: &Message, peer: &Peer) -> bool {
    if message.destination.as_deref() != Some("org.freedesktop.DBus") {
        return false;
    }
    let body = match message.member.as_deref() {
        Some("Hello") => vec![Value::string(CLIENT)],
        Some("GetNameOwner") => vec![Value::string(SERVICE)],
        Some("NameHasOwner") => vec![Value::Bool(true)],
        _ => Vec::new(),
    };
    peer.send(
        Message {
            sender: Some("org.freedesktop.DBus".to_owned()),
            ..Message::method_return(message, body)
        },
        &[],
    );
    true
}
