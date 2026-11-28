use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::backend::{stream, timing};
use crate::proto::x11::{
    self as proto, Event, Packet, Property, Setup, SetupReply, Socket, XError,
};
use crate::{Error, ProtocolError, Result};

/// What [`crate::backend::select`] read from the environment and the host.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    pub(crate) display: String,
    pub(crate) authority: Option<PathBuf>,
    /// `~/.Xauthority` names the host each cookie is for.
    pub(crate) hostname: Vec<u8>,
}

/// One connection to the X server. Requests go out at once; events that arrive while waiting for
/// a reply wait in a queue for [`Connection::next_event`].
pub(crate) struct Connection {
    stream: UnixStream,
    setup: Setup,
    root: u32,
    ids_used: u32,
    sequence: u16,
    buffer: Vec<u8>,
    events: VecDeque<Event>,
    atoms: HashMap<String, u32>,
    /// How long a request waits for its reply: [`timing::DISPLAY_REPLY`], shorter in tests.
    reply_wait: Duration,
}

impl Connection {
    pub(crate) fn open(settings: &Settings) -> Result<Self> {
        let display = proto::parse_display(&settings.display).ok_or_else(|| {
            let message = format!("DISPLAY={:?} is not a local X11 display", settings.display);
            Error::Connect(io::Error::new(io::ErrorKind::InvalidInput, message))
        })?;
        let stream = connect(&display.sockets).map_err(Error::Connect)?;
        let cookie = settings
            .authority
            .as_ref()
            .and_then(|path| fs::read(path).ok())
            .and_then(|file| proto::find_cookie(&file, display.number, &settings.hostname));
        let setup = handshake(&stream, cookie.as_deref(), timing::DISPLAY_REPLY)?;
        let root = *setup
            .roots
            .get(usize::from(display.screen))
            .ok_or_else(|| {
                let message = format!("the X server has no screen {}", display.screen);
                Error::Protocol(ProtocolError::new(message))
            })?;
        Ok(Self {
            stream,
            setup,
            root,
            ids_used: 0,
            sequence: 0,
            buffer: Vec::new(),
            events: VecDeque::new(),
            atoms: HashMap::new(),
            reply_wait: timing::DISPLAY_REPLY,
        })
    }

    pub(crate) fn root(&self) -> u32 {
        self.root
    }

    pub(crate) fn keycodes(&self) -> (u8, u8) {
        (self.setup.min_keycode, self.setup.max_keycode)
    }

    /// The client that created `window`: the server gives each client its own block of ids.
    pub(crate) fn client_of(&self, window: u32) -> u32 {
        window & !self.setup.resource_id_mask
    }

    /// The window with the keyboard focus, or `None` when no window has it.
    pub(crate) fn focused_window(&mut self) -> Result<Option<u32>> {
        let reply = self.call(proto::get_input_focus())?;
        let window = proto::read_input_focus(&reply).ok_or_else(unreadable)?;
        Ok((window > 1).then_some(window))
    }

    pub(crate) fn new_id(&mut self) -> Result<u32> {
        let index = self.ids_used.saturating_add(1);
        let id = self.setup.resource_id(index).ok_or_else(|| {
            Error::Protocol(ProtocolError::new("letme used up its X11 resource ids"))
        })?;
        self.ids_used = index;
        Ok(id)
    }

    /// Sends a request built by [`crate::proto::x11`]; `None` means it was too long to build.
    pub(crate) fn send(&mut self, request: Option<Vec<u8>>) -> Result<u16> {
        let request = self.fitting(request)?;
        letme_sys::send_all(&self.stream, &request).map_err(Error::Disconnected)?;
        self.sequence = self.sequence.wrapping_add(1);
        Ok(self.sequence)
    }

    /// Sends the requests in one write. The kernel queues a write of a few hundred bytes to a
    /// Unix socket whole, so the server gets all of them or none, even when a signal ends the
    /// process during the write.
    pub(crate) fn send_together(&mut self, requests: Vec<Option<Vec<u8>>>) -> Result<()> {
        let mut bytes = Vec::new();
        let mut sequence = self.sequence;
        for request in requests {
            bytes.extend_from_slice(&self.fitting(request)?);
            sequence = sequence.wrapping_add(1);
        }
        letme_sys::send_all(&self.stream, &bytes).map_err(Error::Disconnected)?;
        self.sequence = sequence;
        Ok(())
    }

    pub(crate) fn call(&mut self, request: Option<Vec<u8>>) -> Result<Vec<u8>> {
        let sequence = self.send(request)?;
        self.reply(sequence)
    }

    /// Returns once the server has carried out every request sent so far, with the first error
    /// any of them caused.
    pub(crate) fn sync(&mut self) -> Result<()> {
        self.call(proto::get_input_focus()).map(|_| ())
    }

    pub(crate) fn atom(&mut self, name: &str) -> Result<u32> {
        if let Some(&atom) = self.atoms.get(name) {
            return Ok(atom);
        }
        let reply = self.call(proto::intern_atom(name))?;
        let atom = proto::read_atom(&reply).ok_or_else(unreadable)?;
        self.atoms.insert(name.to_owned(), atom);
        Ok(atom)
    }

    pub(crate) fn atom_name(&mut self, atom: u32) -> Result<String> {
        for (name, &known) in &self.atoms {
            if known == atom {
                return Ok(name.clone());
            }
        }
        let reply = self.call(proto::get_atom_name(atom))?;
        let name = proto::read_atom_name(&reply).ok_or_else(unreadable)?;
        self.atoms.insert(name.clone(), atom);
        Ok(name)
    }

    pub(crate) fn max_request_bytes(&self) -> usize {
        self.setup.max_request_bytes
    }

    pub(crate) fn property(
        &mut self,
        window: u32,
        property: u32,
        delete: bool,
    ) -> Result<Property> {
        match self.get_property(window, property, delete)? {
            Answer::Reply(property) => Ok(property),
            Answer::Rejected(error) => Err(rejected(error, Rejected::This)),
        }
    }

    /// `None` when the window no longer exists: another client's window can close at any moment.
    pub(crate) fn window_property(
        &mut self,
        window: u32,
        property: u32,
    ) -> Result<Option<Property>> {
        match self.get_property(window, property, false)? {
            Answer::Reply(property) => Ok(Some(property)),
            Answer::Rejected(error) if error.code == BAD_WINDOW => Ok(None),
            Answer::Rejected(error) => Err(rejected(error, Rejected::This)),
        }
    }

    /// The extension's major opcode, or `None` when the server lacks it.
    pub(crate) fn extension(&mut self, name: &str) -> Result<Option<u8>> {
        let reply = self.call(proto::query_extension(name))?;
        match proto::read_extension(&reply).ok_or_else(unreadable)? {
            proto::Extension::Present { opcode } => Ok(Some(opcode)),
            proto::Extension::Missing => Ok(None),
        }
    }

    /// The next event, or `None` when `deadline` passes first. An error the server reports for
    /// an earlier request comes back as `Err`.
    pub(crate) fn next_event(&mut self, deadline: Option<Instant>) -> Result<Option<Event>> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        loop {
            let Some(packet) = self.read_packet(deadline)? else {
                return Ok(None);
            };
            match proto::read_packet(&packet).ok_or_else(unreadable)? {
                Packet::Event(event) => return Ok(Some(event)),
                Packet::Error(error) => return Err(rejected(error, Rejected::Earlier)),
                Packet::Reply { .. } => {}
            }
        }
    }

    fn fitting(&self, request: Option<Vec<u8>>) -> Result<Vec<u8>> {
        request
            .filter(|bytes| bytes.len() <= self.setup.max_request_bytes)
            .ok_or_else(|| {
                Error::Protocol(ProtocolError::new(
                    "the X server cannot take a request this long",
                ))
            })
    }

    fn get_property(
        &mut self,
        window: u32,
        property: u32,
        delete: bool,
    ) -> Result<Answer<Property>> {
        let get = proto::GetProperty {
            window,
            property,
            delete,
        };
        let sequence = self.send(proto::get_property(&get))?;
        Ok(match self.answer(sequence)? {
            Answer::Reply(reply) => {
                Answer::Reply(proto::read_property(&reply).ok_or_else(unreadable)?)
            }
            Answer::Rejected(error) => Answer::Rejected(error),
        })
    }

    fn reply(&mut self, sequence: u16) -> Result<Vec<u8>> {
        match self.answer(sequence)? {
            Answer::Reply(reply) => Ok(reply),
            Answer::Rejected(error) => Err(rejected(error, Rejected::This)),
        }
    }

    /// The server's answer to the request numbered `sequence`. An error for an earlier request
    /// without a reply is reported here, as the first moment the caller can hear of it. A server
    /// that does not answer in time is [`Error::Disconnected`], so the next call connects again.
    fn answer(&mut self, sequence: u16) -> Result<Answer<Vec<u8>>> {
        let deadline = timing::deadline(self.reply_wait);
        loop {
            let packet = self.read_packet(Some(deadline))?.ok_or_else(|| {
                let message = "the X server did not answer in time";
                Error::Disconnected(io::Error::new(io::ErrorKind::TimedOut, message))
            })?;
            match proto::read_packet(&packet).ok_or_else(unreadable)? {
                Packet::Reply { sequence: answered } if answered == sequence => {
                    return Ok(Answer::Reply(packet));
                }
                Packet::Reply { .. } => {}
                Packet::Error(error) if error.sequence == sequence => {
                    return Ok(Answer::Rejected(error));
                }
                Packet::Error(error) => return Err(rejected(error, Rejected::Earlier)),
                Packet::Event(event) => self.events.push_back(event),
            }
        }
    }

    fn read_packet(&mut self, deadline: Option<Instant>) -> Result<Option<Vec<u8>>> {
        if !self.fill(proto::packet::HEAD, deadline)? {
            return Ok(None);
        }
        let head = self
            .buffer
            .first_chunk::<{ proto::packet::HEAD }>()
            .ok_or_else(unreadable)?;
        let length = proto::packet_length(head).ok_or_else(unreadable)?;
        if !self.fill(length, deadline)? {
            return Ok(None);
        }
        Ok(Some(self.buffer.drain(..length).collect()))
    }

    fn fill(&mut self, length: usize, deadline: Option<Instant>) -> Result<bool> {
        let socket = &self.stream;
        stream::fill(socket, &mut self.buffer, length, deadline, |chunk| {
            let mut reader = socket;
            reader.read(chunk)
        })
    }
}

/// The first of `sockets` that takes the connection. As in libxcb, one that does not exist or
/// refuses gives way to the next, and any other error ends the search; a system without abstract
/// sockets gives way too.
fn connect(sockets: &[Socket]) -> io::Result<UnixStream> {
    let mut last = io::Error::new(io::ErrorKind::NotFound, "the display names no socket");
    for socket in sockets {
        let connected = match socket {
            Socket::Abstract(name) => letme_sys::connect_abstract(name),
            Socket::Path(path) => UnixStream::connect(path),
        };
        match connected {
            Ok(stream) => return Ok(stream),
            Err(error) if gives_way(&error) => last = error,
            Err(error) => return Err(error),
        }
    }
    Err(last)
}

fn gives_way(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused | io::ErrorKind::Unsupported
    )
}

/// `wait` limits each read of the server's answer.
fn handshake(stream: &UnixStream, cookie: Option<&[u8]>, wait: Duration) -> Result<Setup> {
    let (name, data): (&[u8], &[u8]) = match cookie {
        Some(cookie) => (b"MIT-MAGIC-COOKIE-1", cookie),
        None => (&[], &[]),
    };
    let request = proto::setup_request(name, data).ok_or_else(unreadable)?;
    letme_sys::send_all(stream, &request).map_err(Error::Connect)?;
    stream
        .set_read_timeout(Some(wait))
        .map_err(Error::Connect)?;
    let mut reader = stream;
    let mut head = [0; 8];
    reader.read_exact(&mut head).map_err(no_setup)?;
    let mut reply = head.to_vec();
    reply.resize(proto::setup_length(head).ok_or_else(unreadable)?, 0);
    if let Some(rest) = reply.get_mut(head.len()..) {
        reader.read_exact(rest).map_err(no_setup)?;
    }
    match proto::read_setup(&reply).ok_or_else(unreadable)? {
        SetupReply::Accepted(setup) => Ok(setup),
        SetupReply::Refused(reason) => {
            let message = format!("the X server refused the connection: {reason}");
            Err(Error::Connect(io::Error::new(
                io::ErrorKind::PermissionDenied,
                message,
            )))
        }
    }
}

fn no_setup(error: io::Error) -> Error {
    if stream::is_timeout(&error) {
        let message = "the X server did not answer the connection setup in time";
        return Error::Connect(io::Error::new(io::ErrorKind::TimedOut, message));
    }
    Error::Connect(error)
}

fn unreadable() -> Error {
    Error::Protocol(ProtocolError::new(
        "the X server sent a reply letme cannot read",
    ))
}

/// A reply, or the error the server sent instead.
enum Answer<T> {
    Reply(T),
    Rejected(XError),
}

#[derive(Clone, Copy)]
enum Rejected {
    /// The error answers the request being waited for.
    This,
    /// The error answers an earlier request that has no reply.
    Earlier,
}

const BAD_WINDOW: u8 = 3;

fn rejected(error: XError, which: Rejected) -> Error {
    let name = match error.code {
        2 => "BadValue",
        BAD_WINDOW => "BadWindow",
        5 => "BadAtom",
        8 => "BadMatch",
        10 => "BadAccess",
        16 => "BadLength",
        _ => "an error",
    };
    let request = match which {
        Rejected::This => "request",
        Rejected::Earlier => "an earlier request",
    };
    let message = format!(
        "the X server rejected {request} {}.{} with {name} (code {}, value {:#x})",
        error.major, error.minor, error.code, error.value
    );
    Error::Protocol(ProtocolError::new(message))
}

#[cfg(test)]
impl Connection {
    /// A connection over `stream` that skips the setup, for tests against a scripted server.
    pub(crate) fn from_stream(stream: UnixStream, setup: Setup) -> Self {
        let root = setup.roots.first().copied().unwrap_or_default();
        Self {
            stream,
            setup,
            root,
            ids_used: 0,
            sequence: 0,
            buffer: Vec::new(),
            events: VecDeque::new(),
            atoms: HashMap::new(),
            reply_wait: timing::DISPLAY_REPLY,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, BAD_WINDOW, ROOT, error, selection_notify};
    use super::*;
    use crate::backend::timing;

    const CREATE_WINDOW: u8 = 1;
    const GET_ATOM_NAME: u8 = 17;
    const GET_PROPERTY: u8 = 20;

    fn rejection<T: std::fmt::Debug>(result: Result<T>) -> ProtocolError {
        match result {
            Err(Error::Protocol(error)) => error,
            other => panic!("expected a rejection, got {other:?}"),
        }
    }

    #[test]
    fn an_error_for_the_request_is_its_rejection() {
        let mut connection = fake_server::serve(|request, _| {
            error(request.sequence, BAD_WINDOW, 0x222, request.opcode)
        });
        let rejected = rejection(connection.property(0x222, proto::WM_NAME, false));
        let expected = "the X server rejected request 20.0 with BadWindow (code 3, value 0x222)";
        assert_eq!(rejected.to_string(), expected);
    }

    #[test]
    fn an_error_for_an_earlier_request_is_not_the_current_requests() {
        let mut connection = fake_server::serve(|request, _| match request.opcode {
            CREATE_WINDOW => error(request.sequence, BAD_WINDOW, ROOT, CREATE_WINDOW),
            GET_PROPERTY => fake_server::property(request.sequence, proto::ATOM, 32, &[]),
            _ => Vec::new(),
        });
        let window = connection.new_id().unwrap();
        connection
            .send(proto::create_input_window(window, ROOT, 0))
            .unwrap();
        let rejected = rejection(connection.window_property(ROOT, proto::WM_NAME));
        assert!(rejected.to_string().contains("an earlier request 1.0"));
    }

    #[test]
    fn an_atom_name_is_asked_once_and_never_for_an_interned_atom() {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let mut connection = fake_server::serve(move |request, atoms| {
            atoms.get("image/png");
            match request.opcode {
                GET_ATOM_NAME => {
                    log.lock().unwrap().push(request.word(0));
                    atoms.name_reply(request.sequence, request.word(0))
                }
                _ => Vec::new(),
            }
        });
        let targets = connection.atom("TARGETS").unwrap();
        assert_eq!(connection.atom_name(targets).unwrap(), "TARGETS");
        let png = targets + 1;
        assert_eq!(connection.atom_name(png).unwrap(), "image/png");
        assert_eq!(connection.atom_name(png).unwrap(), "image/png");
        assert_eq!(*asked.lock().unwrap(), [png]);
    }

    #[test]
    fn a_closed_window_has_no_properties() {
        let mut connection = fake_server::serve(|request, _| {
            error(request.sequence, BAD_WINDOW, 0x222, request.opcode)
        });
        let property = connection.window_property(0x222, proto::WM_NAME).unwrap();
        assert!(property.is_none());
    }

    #[test]
    fn a_packet_cut_by_a_timeout_is_read_whole_later() {
        let (mut connection, mut server) = fake_server::pair();
        let event = selection_notify(1, 2, 3, 4);
        server.write_all(&event[..10]).unwrap();
        let deadline = timing::deadline(timing::FOCUS_POLL);
        assert_eq!(connection.next_event(Some(deadline)).unwrap(), None);
        server.write_all(&event[10..]).unwrap();
        let expected = Event::SelectionNotify {
            requestor: 1,
            selection: 2,
            target: 3,
            property: 4,
        };
        assert_eq!(connection.next_event(None).unwrap(), Some(expected));
    }

    #[test]
    fn a_server_that_never_answers_ends_the_connection() {
        let (mut connection, _server) = fake_server::pair();
        connection.reply_wait = timing::SILENT_SERVER_REPLY;
        let result = connection.sync();
        assert!(matches!(result, Err(Error::Disconnected(_))), "{result:?}");
    }

    #[test]
    fn a_server_that_never_answers_the_setup_is_not_connected() {
        let (client, _server) = UnixStream::pair().unwrap();
        let result = handshake(&client, None, timing::SILENT_SERVER_REPLY);
        let Err(Error::Connect(error)) = result else {
            panic!("expected a failed connect, got {result:?}");
        };
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn an_abstract_socket_nobody_listens_on_gives_way_to_the_socket_file() {
        let dir = std::env::temp_dir().join(format!("letme-x11-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("X0");
        let _stale = fs::remove_file(&file);
        let _listener = std::os::unix::net::UnixListener::bind(&file).unwrap();
        let unheard = format!("letme-x11-test-{}-unheard", std::process::id());
        let sockets = [Socket::Abstract(unheard.into_bytes()), Socket::Path(file)];
        let connected = connect(&sockets);
        fs::remove_dir_all(dir).unwrap();
        connected.unwrap();
    }
}
