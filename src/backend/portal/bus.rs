//! One connection to the session bus. A thread reads every message: a reply goes to the call
//! that waits for it, a signal or a call to `letme` to each subscriber whose rule it matches.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::backend::sync::lock;
use crate::backend::timing;
use crate::proto::dbus::address::Endpoint;
use crate::proto::dbus::sasl::{self, Exchange, Step};
use crate::proto::dbus::{
    Kind, Message, NO_REPLY_EXPECTED, PREAMBLE, Rule, Value, message_length, unix_fds,
};
use crate::{Error, ProtocolError, Result};

const BUS_NAME: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
pub(crate) const UNKNOWN_METHOD: &str = "org.freedesktop.DBus.Error.UnknownMethod";
/// The longest line the bus sends while authenticating is its GUID after `OK`.
const MAX_AUTH_LINE: usize = 512;

pub(crate) struct Bus {
    stream: UnixStream,
    writer: Arc<Mutex<Writer>>,
    shared: Arc<Shared>,
    unique_name: String,
    unix_fds: bool,
}

struct Writer {
    stream: UnixStream,
    serial: u32,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    answered: Condvar,
}

#[derive(Default)]
struct State {
    /// The calls that wait, by serial, with their reply once it came.
    waiting: HashMap<u32, Option<Reply>>,
    subscribers: Vec<Subscriber>,
    /// Why the connection ended, once it did.
    ended: Option<String>,
}

struct Subscriber {
    rule: Rule,
    /// The unique name the message must come from, when the rule names a sender.
    sender: Option<String>,
    messages: Sender<Message>,
}

/// A method return or an error, with the descriptors that came with it.
#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) message: Message,
    fds: Vec<Option<OwnedFd>>,
}

impl Reply {
    /// The descriptor an `h` argument refers to; each comes out once.
    pub(crate) fn take_fd(&mut self, argument: &Value) -> Option<OwnedFd> {
        let index = usize::try_from(argument.as_fd()?).ok()?;
        self.fds.get_mut(index)?.take()
    }

    pub(crate) fn error_name(&self) -> Option<&str> {
        (self.message.kind == Kind::Error)
            .then_some(self.message.error_name.as_deref())
            .flatten()
    }

    /// An error reply as an [`Error::Protocol`] that names the method `member` and the error.
    pub(crate) fn or_error(self, member: &str) -> Result<Self> {
        if self.message.kind != Kind::Error {
            return Ok(self);
        }
        let name = self.error_name().unwrap_or_default();
        let text = self.message.arg(0).and_then(Value::as_str).unwrap_or("");
        let message = format!("{member} failed: {name}: {text}");
        Err(Error::Protocol(ProtocolError::new(message)))
    }
}

impl Bus {
    /// Connects to the first endpoint that answers, and says `Hello`.
    pub(crate) fn connect(endpoints: &[Endpoint], timeout: Duration) -> Result<Self> {
        Self::over(open(endpoints)?, timeout)
    }

    /// Authenticates on `stream` and says `Hello`; `timeout` limits each answer.
    pub(crate) fn over(stream: UnixStream, timeout: Duration) -> Result<Self> {
        stream
            .set_read_timeout(Some(timeout))
            .map_err(Error::Connect)?;
        let unix_fds = authenticate(&stream)?;
        stream.set_read_timeout(None).map_err(Error::Connect)?;
        let reader = stream.try_clone().map_err(Error::Connect)?;
        let writer = Writer {
            stream: stream.try_clone().map_err(Error::Connect)?,
            serial: 0,
        };
        let mut bus = Self {
            stream,
            writer: Arc::new(Mutex::new(writer)),
            shared: Arc::default(),
            unique_name: String::new(),
            unix_fds,
        };
        let shared = Arc::clone(&bus.shared);
        let replies = Arc::clone(&bus.writer);
        thread::Builder::new()
            .name("letme-bus".to_owned())
            .spawn(move || read_messages(&reader, &shared, &replies))
            .map_err(Error::Thread)?;
        let hello = bus.call(&bus_call("Hello", Vec::new()), timeout)?;
        let name = hello.message.arg(0).and_then(Value::as_str);
        name.ok_or_else(unreadable)?
            .clone_into(&mut bus.unique_name);
        Ok(bus)
    }

    pub(crate) fn unique_name(&self) -> &str {
        &self.unique_name
    }

    pub(crate) fn passes_fds(&self) -> bool {
        self.unix_fds
    }

    /// The reply to `call`; an error reply is an [`Error::Protocol`].
    pub(crate) fn call(&self, call: &Message, timeout: Duration) -> Result<Reply> {
        let reply = self.call_for_reply(call, timeout)?;
        reply.or_error(call.member.as_deref().unwrap_or_default())
    }

    /// The reply to `call`, an error reply too.
    pub(crate) fn call_for_reply(&self, call: &Message, timeout: Duration) -> Result<Reply> {
        let destination = call.destination.clone().unwrap_or_default();
        let member = call.member.clone().unwrap_or_default();
        let serial = self.send(call, true)?;
        let deadline = timing::deadline(timeout);
        let mut state = lock(&self.shared.state);
        loop {
            if let Some(reply) = state.waiting.get_mut(&serial).and_then(Option::take) {
                state.waiting.remove(&serial);
                return Ok(reply);
            }
            if let Some(reason) = &state.ended {
                return Err(ended(reason));
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                state.waiting.remove(&serial);
                let message = format!("{destination} did not answer {member} in time");
                return Err(Error::Protocol(ProtocolError::new(message)));
            };
            state = self
                .shared
                .answered
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Sends a message that needs no answer, such as a reply.
    pub(crate) fn send_only(&self, message: &Message) -> Result<()> {
        self.send(message, false).map(drop)
    }

    /// Sends each message that matches `rule`, from the unique name that owns `sender` now, to
    /// `messages`. A signal rule is added to the bus too.
    pub(crate) fn subscribe(
        &self,
        rule: Rule,
        sender: Option<&str>,
        messages: Sender<Message>,
    ) -> Result<()> {
        let sender = match sender {
            Some(name) if name.starts_with(':') => Some(name.to_owned()),
            Some(name) => Some(self.name_owner(name)?),
            None => None,
        };
        if rule.is_signal() {
            self.call(
                &bus_call("AddMatch", vec![Value::String(rule.text())]),
                timing::BUS_REPLY,
            )?;
        }
        lock(&self.shared.state).subscribers.push(Subscriber {
            rule,
            sender,
            messages,
        });
        Ok(())
    }

    /// A new channel with the messages that match `rule`, as [`Bus::subscribe`] sends them.
    pub(crate) fn messages(&self, rule: Rule, sender: Option<&str>) -> Result<Receiver<Message>> {
        let (messages, receiver) = mpsc::channel();
        self.subscribe(rule, sender, messages)?;
        Ok(receiver)
    }

    pub(crate) fn unsubscribe(&self, rule: &Rule) -> Result<()> {
        lock(&self.shared.state)
            .subscribers
            .retain(|subscriber| subscriber.rule != *rule);
        if !rule.is_signal() {
            return Ok(());
        }
        let mut remove = bus_call("RemoveMatch", vec![Value::String(rule.text())]);
        remove.flags |= NO_REPLY_EXPECTED;
        self.send_only(&remove)
    }

    pub(crate) fn name_owner(&self, name: &str) -> Result<String> {
        let call = bus_call("GetNameOwner", vec![Value::string(name)]);
        let reply = self.call(&call, timing::BUS_REPLY)?;
        let owner = reply.message.arg(0).and_then(Value::as_str);
        owner.map(str::to_owned).ok_or_else(unreadable)
    }

    pub(crate) fn has_owner(&self, name: &str, timeout: Duration) -> Result<bool> {
        let reply = self.call(
            &bus_call("NameHasOwner", vec![Value::string(name)]),
            timeout,
        )?;
        reply
            .message
            .arg(0)
            .and_then(Value::as_bool)
            .ok_or_else(unreadable)
    }

    /// The serial the message went out with.
    fn send(&self, message: &Message, wants_reply: bool) -> Result<u32> {
        let mut writer = lock(&self.writer);
        let serial = writer.next_serial();
        let bytes = message.encode(serial).ok_or_else(|| {
            Error::Protocol(ProtocolError::new(
                "a D-Bus message letme built breaks the format",
            ))
        })?;
        if wants_reply {
            let mut state = lock(&self.shared.state);
            if let Some(reason) = &state.ended {
                return Err(ended(reason));
            }
            state.waiting.insert(serial, None);
        }
        letme_sys::send_all(&writer.stream, &bytes).map_err(Error::Disconnected)?;
        Ok(serial)
    }
}

impl Drop for Bus {
    /// Ends the reading thread, which drops every subscriber's channel.
    fn drop(&mut self) {
        let _already_closed = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

impl Writer {
    /// Serials go up from 1; 0 is not one.
    fn next_serial(&mut self) -> u32 {
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        self.serial
    }
}

pub(crate) fn bus_call(member: &str, body: Vec<Value>) -> Message {
    Message::method_call(BUS_NAME, BUS_PATH, BUS_NAME, member, body)
}

fn open(endpoints: &[Endpoint]) -> Result<UnixStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the bus address names no socket");
    for endpoint in endpoints {
        let connected = match endpoint {
            Endpoint::Path(path) => UnixStream::connect(OsStr::from_bytes(path)),
            Endpoint::Abstract(name) => letme_sys::connect_abstract(name),
        };
        match connected {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(Error::Connect(last))
}

/// Whether the bus passes descriptors.
fn authenticate(stream: &UnixStream) -> Result<bool> {
    letme_sys::send_all(stream, sasl::AUTH).map_err(Error::Connect)?;
    let mut exchange = Exchange::default();
    loop {
        let line = read_line(stream)?;
        match exchange.next(&line) {
            Step::Send(bytes) => letme_sys::send_all(stream, bytes).map_err(Error::Connect)?,
            Step::Begin { unix_fds } => {
                letme_sys::send_all(stream, sasl::BEGIN).map_err(Error::Connect)?;
                return Ok(unix_fds);
            }
            Step::Refused => {
                let message = "the session bus refused to authenticate letme";
                return Err(Error::Connect(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    message,
                )));
            }
        }
    }
}

/// One line without its `\r\n`. The bus sends nothing before `letme` answers a line, so a read
/// one byte at a time never takes a byte of the next.
fn read_line(mut stream: &UnixStream) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    let mut byte = [0];
    while !line.ends_with(b"\r\n") {
        if line.len() > MAX_AUTH_LINE {
            return Err(unreadable());
        }
        match stream.read(&mut byte) {
            Ok(0) => return Err(Error::Connect(io::ErrorKind::UnexpectedEof.into())),
            Ok(_) => line.extend_from_slice(&byte),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Error::Connect(error)),
        }
    }
    line.truncate(line.len().saturating_sub(2));
    Ok(line)
}

/// The reading thread, until the connection ends.
fn read_messages(stream: &UnixStream, shared: &Shared, writer: &Mutex<Writer>) {
    let reason = match read_until_error(stream, shared, writer) {
        Ok(()) => "the session bus closed the connection".to_owned(),
        Err(error) => format!("the session bus connection failed: {error}"),
    };
    let mut state = lock(&shared.state);
    state.ended = Some(reason);
    state.subscribers.clear();
    shared.answered.notify_all();
}

fn read_until_error(
    stream: &UnixStream,
    shared: &Shared,
    writer: &Mutex<Writer>,
) -> io::Result<()> {
    let mut buffer = Vec::new();
    let mut fds = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let received = letme_sys::recv_with_fds(stream, &mut chunk, &mut fds)?;
        if received == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(chunk.get(..received).unwrap_or(&[]));
        while let Some(bytes) = next_message(&mut buffer)? {
            let count = usize::try_from(unix_fds(&bytes))
                .unwrap_or(usize::MAX)
                .min(fds.len());
            let passed: Vec<Option<OwnedFd>> = fds.drain(..count).map(Some).collect();
            if let Some(message) = Message::decode(&bytes) {
                dispatch(message, passed, shared, writer);
            }
        }
    }
}

/// The next whole message the buffer holds, taken out of it.
fn next_message(buffer: &mut Vec<u8>) -> io::Result<Option<Vec<u8>>> {
    let Some(preamble) = buffer.get(..PREAMBLE) else {
        return Ok(None);
    };
    let length = message_length(preamble).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "a message letme cannot frame")
    })?;
    if buffer.len() < length {
        return Ok(None);
    }
    Ok(Some(buffer.drain(..length).collect()))
}

fn dispatch(message: Message, fds: Vec<Option<OwnedFd>>, shared: &Shared, writer: &Mutex<Writer>) {
    let mut state = lock(&shared.state);
    match message.kind {
        Kind::MethodReturn | Kind::Error => {
            let serial = message.reply_serial.unwrap_or(0);
            if let Some(slot) = state.waiting.get_mut(&serial) {
                *slot = Some(Reply { message, fds });
                shared.answered.notify_all();
            }
        }
        Kind::Signal => {
            state.subscribers.retain(|subscriber| {
                !subscriber.wants(&message) || subscriber.messages.send(message.clone()).is_ok()
            });
        }
        Kind::MethodCall => {
            let taken = state
                .subscribers
                .iter()
                .filter(|subscriber| subscriber.wants(&message))
                .any(|subscriber| subscriber.messages.send(message.clone()).is_ok());
            drop(state);
            if !taken && message.flags & NO_REPLY_EXPECTED == 0 {
                let error = Message::error(&message, UNKNOWN_METHOD, "letme has no such method");
                let mut writer = lock(writer);
                let serial = writer.next_serial();
                if let Some(bytes) = error.encode(serial) {
                    let _caller_gone = letme_sys::send_all(&writer.stream, &bytes);
                }
            }
        }
    }
}

impl Subscriber {
    fn wants(&self, message: &Message) -> bool {
        self.rule.matches(message)
            && self
                .sender
                .as_ref()
                .is_none_or(|sender| message.sender.as_ref() == Some(sender))
    }
}

fn ended(reason: &str) -> Error {
    Error::Disconnected(io::Error::new(
        io::ErrorKind::ConnectionAborted,
        reason.to_owned(),
    ))
}

pub(crate) fn unreadable() -> Error {
    Error::Protocol(ProtocolError::new(
        "the session bus sent a message letme cannot read",
    ))
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write;

    use super::super::fake_bus::{self, CLIENT, SERVICE};
    use super::*;

    fn example(member: &str) -> Message {
        Message::method_call(
            "org.example",
            "/org/example",
            "org.example",
            member,
            Vec::new(),
        )
    }

    #[test]
    fn hello_gives_the_unique_name_and_descriptors_pass() {
        let (bus, log) = fake_bus::serve(|_, _| {});
        assert_eq!(bus.unique_name(), CLIENT);
        assert!(bus.passes_fds());
        assert_eq!(log.calls("Hello").len(), 1);
    }

    #[test]
    fn a_reply_comes_back_to_its_call_with_its_descriptor() {
        let (bus, _log) = fake_bus::serve(|call, peer| {
            let (reader, mut writer) = letme_sys::pipe().unwrap();
            writer.write_all(b"through the pipe").unwrap();
            peer.reply_with_fd(call, OwnedFd::from(reader));
        });
        let mut reply = bus.call(&example("Open"), timing::BUS_REPLY).unwrap();
        let argument = reply.message.arg(0).cloned().unwrap();
        let mut file = File::from(reply.take_fd(&argument).unwrap());
        assert!(reply.take_fd(&argument).is_none());
        let mut text = [0; 16];
        file.read_exact(&mut text).unwrap();
        assert_eq!(&text, b"through the pipe");
    }

    #[test]
    fn a_message_letme_cannot_read_takes_its_descriptors_with_it() {
        let (bus, _log) = fake_bus::serve(|call, peer| {
            let (unread, _closed) = letme_sys::pipe().unwrap();
            let later = Message::signal("/org/example", "org.example", "Later", Vec::new());
            let unknown_kind = |bytes: &mut [u8]| bytes[1] = 9;
            peer.send_edited(later, &[OwnedFd::from(unread)], unknown_kind);
            let (reader, mut writer) = letme_sys::pipe().unwrap();
            writer.write_all(b"the reply's").unwrap();
            peer.reply_with_fd(call, OwnedFd::from(reader));
        });
        let mut reply = bus.call(&example("Open"), timing::BUS_REPLY).unwrap();
        let argument = reply.message.arg(0).cloned().unwrap();
        let mut text = String::new();
        File::from(reply.take_fd(&argument).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "the reply's");
    }

    #[test]
    fn an_error_reply_names_the_method_and_the_error() {
        let (bus, _log) = fake_bus::serve(|call, peer| peer.fail(call, "org.example.Error.No"));
        let error = bus.call(&example("Open"), timing::BUS_REPLY).unwrap_err();
        let Error::Protocol(error) = error else {
            panic!("{error:?}");
        };
        assert!(
            error
                .to_string()
                .starts_with("Open failed: org.example.Error.No")
        );
        let reply = bus
            .call_for_reply(&example("Open"), timing::BUS_REPLY)
            .unwrap();
        assert_eq!(reply.error_name(), Some("org.example.Error.No"));
    }

    #[test]
    fn a_call_without_an_answer_gives_up_at_its_limit() {
        let (bus, _log) = fake_bus::serve(|_, _| {});
        let error = bus.call(&example("Hang"), Duration::ZERO).unwrap_err();
        assert!(matches!(error, Error::Protocol(_)));
    }

    #[test]
    fn a_signal_reaches_the_subscriber_only_from_the_name_it_named() {
        let (bus, log) = fake_bus::serve(|call, peer| {
            let forged = Message {
                sender: Some(":1.99".to_owned()),
                ..Message::signal(
                    "/org/example",
                    "org.example",
                    "Changed",
                    vec![Value::Uint32(1)],
                )
            };
            peer.send(forged, &[]);
            peer.signal(
                "/org/example",
                "org.example",
                "Changed",
                vec![Value::Uint32(2)],
            );
            peer.signal(
                "/org/other",
                "org.example",
                "Changed",
                vec![Value::Uint32(3)],
            );
            peer.reply(call, Vec::new());
        });
        let rule = Rule::signal("org.example", Some("/org/example"), "org.example", None);
        let changes = bus.messages(rule.clone(), Some("org.example")).unwrap();
        bus.call(&example("Emit"), timing::BUS_REPLY).unwrap();
        let values: Vec<_> = changes
            .try_iter()
            .map(|signal| signal.arg(0).cloned())
            .collect();
        assert_eq!(values, [Some(Value::Uint32(2))]);
        let added = log.calls("AddMatch");
        assert_eq!(
            added[0].arg(0).and_then(Value::as_str),
            Some(rule.text().as_str())
        );
        bus.unsubscribe(&rule).unwrap();
        assert!(fake_bus::eventually(&log, |messages| {
            messages
                .iter()
                .any(|message| message.member.as_deref() == Some("RemoveMatch"))
        }));
    }

    #[test]
    fn a_subscription_the_bus_refused_leaves_no_subscriber() {
        let (bus, _log) = fake_bus::serve(|_, peer| peer.hang_up());
        bus.call(&example("Hang"), timing::BUS_REPLY).unwrap_err();
        let rule = Rule::signal("org.example", None, "org.example", None);
        assert!(bus.messages(rule, None).is_err());
        assert!(lock(&bus.shared.state).subscribers.is_empty());
    }

    #[test]
    fn a_call_to_a_method_letme_does_not_serve_is_refused() {
        let (bus, log) = fake_bus::serve(|call, peer| {
            if call.member.as_deref() == Some("Poke") {
                peer.send(
                    Message::method_call(CLIENT, "/nothing", "org.example", "Ping", Vec::new()),
                    &[],
                );
            }
            peer.reply(call, Vec::new());
        });
        bus.call(&example("Poke"), timing::BUS_REPLY).unwrap();
        bus.call(&example("Sync"), timing::BUS_REPLY).unwrap();
        let refused = log
            .messages()
            .into_iter()
            .find(|message| message.kind == Kind::Error);
        let refused = refused.unwrap();
        assert_eq!(refused.error_name.as_deref(), Some(UNKNOWN_METHOD));
        assert_eq!(refused.destination.as_deref(), Some(SERVICE));
    }

    #[test]
    fn a_closed_connection_ends_the_wait_as_disconnected() {
        let (bus, _log) = fake_bus::serve(|_, peer| peer.hang_up());
        let error = bus.call(&example("Hang"), timing::BUS_REPLY).unwrap_err();
        assert!(matches!(error, Error::Disconnected(_)));
        let again = bus.call(&example("Again"), timing::BUS_REPLY).unwrap_err();
        assert!(matches!(again, Error::Disconnected(_)));
    }
}
