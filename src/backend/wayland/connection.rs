use std::collections::VecDeque;
use std::io::{self, Write};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Instant;

use crate::proto::wayland::display;
use crate::proto::wayland::registry::{self, Global};
use crate::proto::wire::{self, HEADER};
use crate::{Error, ProtocolError, Result};

/// One connection to the compositor. Events come back in order, each for the object it names.
/// The connection reads the registry's events itself, so its globals stay current.
pub(crate) struct Connection {
    stream: UnixStream,
    buffer: Vec<u8>,
    fds: VecDeque<OwnedFd>,
    next_id: u32,
    free_ids: Vec<u32>,
    registry: Option<u32>,
    globals: Vec<Global>,
}

#[derive(Debug)]
pub(crate) struct Event {
    pub(crate) object: u32,
    /// The whole message, for [`crate::proto::wayland`] to read.
    pub(crate) bytes: Vec<u8>,
}

impl Connection {
    /// Connects and reads the globals the compositor offers.
    pub(crate) fn open(socket: &Path) -> Result<Self> {
        let stream = UnixStream::connect(socket).map_err(Error::Connect)?;
        let mut connection = Self::from_stream(stream);
        connection.read_registry()?;
        Ok(connection)
    }

    pub(crate) fn from_stream(stream: UnixStream) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
            fds: VecDeque::new(),
            next_id: display::ID.saturating_add(1),
            free_ids: Vec::new(),
            registry: None,
            globals: Vec::new(),
        }
    }

    pub(crate) fn read_registry(&mut self) -> Result<()> {
        let registry = self.new_id();
        self.send(display::get_registry(registry))?;
        self.registry = Some(registry);
        self.roundtrip().map(drop)
    }

    /// The names of the globals of `interface` the compositor offers now, at the version `letme`
    /// asks for or newer.
    pub(crate) fn globals(&self, (interface, version): (&str, u32)) -> Vec<u32> {
        self.globals
            .iter()
            .filter(|global| global.interface == interface && global.version >= version)
            .map(|global| global.name)
            .collect()
    }

    pub(crate) fn offers(&self, interface: (&str, u32)) -> bool {
        !self.globals(interface).is_empty()
    }

    /// A new object for the first global of `interface`; `None` when the compositor offers none.
    pub(crate) fn bind(&mut self, interface: (&str, u32)) -> Result<Option<u32>> {
        let Some(&name) = self.globals(interface).first() else {
            return Ok(None);
        };
        self.bind_global(name, interface).map(Some)
    }

    /// A new object for the global `name`.
    pub(crate) fn bind_global(&mut self, name: u32, interface: (&str, u32)) -> Result<u32> {
        let registry = self.registry.ok_or_else(unreadable)?;
        let id = self.new_id();
        self.send(registry::bind(registry, name, interface, id))?;
        Ok(id)
    }

    /// One the compositor freed with `delete_id`, else the next unused: the compositor refuses an
    /// id that skips one.
    pub(crate) fn new_id(&mut self) -> u32 {
        self.free_ids.pop().unwrap_or_else(|| {
            let id = self.next_id;
            self.next_id = id.saturating_add(1);
            id
        })
    }

    /// `None` is a request too long to build.
    pub(crate) fn send(&mut self, request: Option<Vec<u8>>) -> Result<()> {
        self.send_with_fds(request, &[])
    }

    pub(crate) fn send_with_fd(
        &mut self,
        request: Option<Vec<u8>>,
        fd: BorrowedFd<'_>,
    ) -> Result<()> {
        self.send_with_fds(request, &[fd])
    }

    /// Returns once the compositor has handled every request sent so far, with the events that
    /// came before its answer.
    pub(crate) fn roundtrip(&mut self) -> Result<Vec<Event>> {
        let callback = self.new_id();
        self.send(display::sync(callback))?;
        let mut events = Vec::new();
        loop {
            let event = self.next_event(None)?.ok_or_else(unreadable)?;
            if event.object == callback {
                return Ok(events);
            }
            events.push(event);
        }
    }

    /// The next event for an object other than `wl_display` and the registry, or `None` when
    /// `deadline` passes first. A `wl_display` error ends the connection, so it comes back as
    /// [`Error::Disconnected`].
    pub(crate) fn next_event(&mut self, deadline: Option<Instant>) -> Result<Option<Event>> {
        loop {
            if !self.fill(HEADER, deadline)? {
                return Ok(None);
            }
            let header = wire::read_header(&self.buffer).ok_or_else(unreadable)?;
            if !self.fill(header.size, deadline)? {
                return Ok(None);
            }
            let bytes: Vec<u8> = self.buffer.drain(..header.size).collect();
            if header.object == display::ID {
                self.display_event(&bytes)?;
            } else if Some(header.object) == self.registry {
                self.registry_event(&bytes)?;
            } else {
                return Ok(Some(Event {
                    object: header.object,
                    bytes,
                }));
            }
        }
    }

    /// The next file descriptor received. An event with an `fd` argument has its descriptor
    /// here by the time the event is read, in the order the events came.
    pub(crate) fn take_fd(&mut self) -> Option<OwnedFd> {
        self.fds.pop_front()
    }

    fn send_with_fds(&mut self, request: Option<Vec<u8>>, fds: &[BorrowedFd<'_>]) -> Result<()> {
        let request = request.ok_or_else(|| {
            Error::Protocol(ProtocolError::new("a Wayland message cannot be this long"))
        })?;
        let sent =
            letme_sys::send_with_fds(&self.stream, &request, fds).map_err(Error::Disconnected)?;
        if let Some(rest) = request.get(sent..) {
            (&self.stream)
                .write_all(rest)
                .map_err(Error::Disconnected)?;
        }
        Ok(())
    }

    /// Reads until the buffer holds `length` bytes. `false` when `deadline` passes first; the
    /// bytes read so far stay for the next call, so a timeout never splits a message.
    fn fill(&mut self, length: usize, deadline: Option<Instant>) -> Result<bool> {
        let mut chunk = [0; 4096];
        while self.buffer.len() < length {
            let timeout = match deadline {
                Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                    Some(left) if !left.is_zero() => Some(left),
                    _ => return Ok(false),
                },
                None => None,
            };
            self.stream
                .set_read_timeout(timeout)
                .map_err(Error::Disconnected)?;
            let mut fds = Vec::new();
            match letme_sys::recv_with_fds(&self.stream, &mut chunk, &mut fds) {
                Ok(0) => return Err(Error::Disconnected(io::ErrorKind::UnexpectedEof.into())),
                Ok(count) => {
                    self.buffer
                        .extend_from_slice(chunk.get(..count).unwrap_or(&[]));
                    self.fds.extend(fds);
                }
                Err(error) if is_timeout(&error) => {}
                Err(error) => return Err(Error::Disconnected(error)),
            }
        }
        Ok(true)
    }

    fn display_event(&mut self, bytes: &[u8]) -> Result<()> {
        match display::event(bytes).ok_or_else(unreadable)? {
            display::Event::DeleteId(id) => self.free_ids.push(id),
            display::Event::Error {
                object,
                code,
                message,
            } => {
                let message = format!(
                    "the compositor ended the connection: error {code} on object {object}: \
                     {message}"
                );
                return Err(Error::Disconnected(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    message,
                )));
            }
            display::Event::Other => {}
        }
        Ok(())
    }

    fn registry_event(&mut self, bytes: &[u8]) -> Result<()> {
        match registry::event(bytes).ok_or_else(unreadable)? {
            registry::Event::Global(global) => self.globals.push(global),
            registry::Event::GlobalRemove(name) => {
                self.globals.retain(|global| global.name != name);
            }
            registry::Event::Other => {}
        }
        Ok(())
    }
}

pub(super) fn unreadable() -> Error {
    Error::Protocol(ProtocolError::new(
        "the compositor sent a message letme cannot read",
    ))
}

/// A read timeout set on the socket ran out.
fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::os::fd::AsFd;
    use std::thread;

    use super::super::fake_server::{self, message, uints};
    use super::*;
    use crate::backend::timing;
    use crate::proto::wayland::interface;
    use crate::proto::wire::read_message;

    #[test]
    fn a_roundtrip_returns_the_events_before_the_answer() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut connection = Connection::from_stream(client);
        let answer = thread::spawn(move || {
            let mut bytes = vec![0; 12];
            server.read_exact(&mut bytes).unwrap();
            let (opcode, mut sync) = read_message(&bytes).unwrap();
            assert_eq!(opcode, 0);
            let callback = sync.uint().unwrap();
            server.write_all(&message(7, 0, |_| {})).unwrap();
            let done = message(callback, 0, |args| {
                args.uint(0);
            });
            server.write_all(&done).unwrap();
        });
        let events = connection.roundtrip().unwrap();
        answer.join().unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].object, 7);
    }

    #[test]
    fn a_freed_id_is_given_out_again() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut connection = Connection::from_stream(client);
        assert_eq!(connection.new_id(), 2);
        let delete = message(display::ID, 1, |args| {
            args.uint(2);
        });
        server.write_all(&delete).unwrap();
        server.write_all(&message(9, 0, |_| {})).unwrap();
        assert_eq!(connection.next_event(None).unwrap().unwrap().object, 9);
        assert_eq!(connection.new_id(), 2);
        assert_eq!(connection.new_id(), 3);
    }

    #[test]
    fn a_display_error_ends_the_connection_with_its_message() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut connection = Connection::from_stream(client);
        let refusal = message(display::ID, 0, |args| {
            args.uint(5).uint(1).string("invalid opcode");
        });
        server.write_all(&refusal).unwrap();
        let error = connection.next_event(None).unwrap_err();
        assert!(matches!(&error, Error::Disconnected(_)));
        let reason = std::error::Error::source(&error).unwrap().to_string();
        assert!(reason.contains("invalid opcode"));
    }

    #[test]
    fn half_a_message_waits_for_the_rest() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut connection = Connection::from_stream(client);
        let whole = message(9, 3, |args| {
            args.uint(42);
        });
        server.write_all(&whole[..6]).unwrap();
        let soon = timing::deadline(timing::FOCUS_POLL);
        assert!(connection.next_event(Some(soon)).unwrap().is_none());
        server.write_all(&whole[6..]).unwrap();
        let event = connection.next_event(None).unwrap().unwrap();
        assert_eq!(event.bytes, whole);
    }

    #[test]
    fn a_descriptor_waits_beside_its_event() {
        let (client, server) = UnixStream::pair().unwrap();
        let mut connection = Connection::from_stream(client);
        let (reader, _writer) = letme_sys::pipe().unwrap();
        let send = message(9, 0, |args| {
            args.string("text/plain");
        });
        letme_sys::send_with_fds(&server, &send, &[reader.as_fd()]).unwrap();
        let event = connection.next_event(None).unwrap().unwrap();
        assert_eq!(event.object, 9);
        assert!(connection.take_fd().is_some());
        assert!(connection.take_fd().is_none());
    }

    const REGISTRY: u32 = 2;

    #[test]
    fn globals_follow_the_registry_after_connect() {
        let (mut connection, log) = fake_server::serve_with(|request, _| {
            let mut events =
                fake_server::globals(request, &[(1, interface::SEAT), (2, interface::OUTPUT)]);
            if request.object == 5 {
                events.push(uints(REGISTRY, 1, &[2]));
            }
            events
        });
        connection.read_registry().unwrap();
        assert_eq!(connection.globals(interface::OUTPUT), [2]);
        assert!(!connection.offers(interface::TOPLEVEL_MANAGER));
        let seat = connection.bind(interface::SEAT).unwrap().unwrap();
        connection.roundtrip().unwrap();
        let requests = log.requests();
        let binds = requests
            .iter()
            .filter_map(|request| fake_server::bound(request, REGISTRY));
        assert_eq!(binds.collect::<Vec<_>>(), [(1, seat)]);
        connection.send(Some(message(5, 0, |_| {}))).unwrap();
        connection.roundtrip().unwrap();
        assert!(connection.globals(interface::OUTPUT).is_empty());
    }
}
