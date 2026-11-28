use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::time::Instant;

use super::devices::{Device, INPUT, Layout};
use crate::backend::{stream, timing};
use crate::proto::ei::{Interface, connection, device, handshake, input, seat, wire};
use crate::proto::xkb::CompiledKeymap;
use crate::{Blocked, Capability, Error, ProtocolError, Result};

/// The largest keymap `letme` reads. A compiled keymap with four layouts is under 300 KiB.
const MAX_KEYMAP: u32 = 1 << 22;

/// A sender connection to an EIS server, and what the server said about its devices. Reading
/// events answers the server's pings, binds new seats and tells new devices `letme` is ready.
pub(crate) struct Connection {
    stream: UnixStream,
    buffer: Vec<u8>,
    fds: VecDeque<OwnedFd>,
    next_id: u64,
    /// The `ei_connection` object.
    object: u64,
    /// The newest serial the server sent, which some requests echo.
    last_serial: u32,
    /// The last sequence number of `start_emulating`.
    sequence: u32,
    /// Each seat, and the input capabilities it offers.
    seats: Vec<(u64, u64)>,
    /// A seat has finished listing its capabilities.
    seat_described: bool,
    devices: Vec<Device>,
    /// The devices and input objects `letme` sent events to since the server last answered a
    /// sync. An `invalid_object` for one of them means the server dropped those events.
    unconfirmed: Vec<u64>,
}

struct Message {
    object: u64,
    bytes: Vec<u8>,
}

impl Connection {
    /// `ConnectToEIS` hands over a non-blocking socket, as libeis makes it. `open` makes it
    /// blocking, so a send to a slow server waits instead of failing.
    pub(crate) fn open(stream: UnixStream, name: &str) -> Result<Self> {
        stream.set_nonblocking(false).map_err(Error::Connect)?;
        let mut connection = Self::from_stream(stream);
        match connection.set_up(name) {
            Ok(()) => Ok(connection),
            Err(Error::Disconnected(error)) => Err(Error::Connect(error)),
            Err(error) => Err(error),
        }
    }

    /// Waits for a seat after the first roundtrip: libei 1.6.0's demo server adds its seat after
    /// it has answered the first `sync`. The roundtrip after the bind brings the devices. A server
    /// that offers no seat leaves the connection without devices.
    fn set_up(&mut self, name: &str) -> Result<()> {
        self.handshake(name)?;
        self.roundtrip()?;
        let deadline = timing::deadline(timing::EIS_REPLY);
        while !self.seat_described {
            let Some(message) = self.next_message(deadline)? else {
                break;
            };
            self.handle(&message)?;
        }
        self.roundtrip()
    }

    fn from_stream(stream: UnixStream) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
            fds: VecDeque::new(),
            next_id: 1,
            object: handshake::ID,
            last_serial: 0,
            sequence: 0,
            seats: Vec::new(),
            seat_described: false,
            devices: Vec::new(),
            unconfirmed: Vec::new(),
        }
    }

    pub(crate) fn devices(&self) -> &[Device] {
        &self.devices
    }

    pub(crate) fn device(&self, id: u64) -> Option<&Device> {
        self.devices.iter().find(|device| device.id == id)
    }

    /// Returns once the server has handled every request sent so far, and `letme` every event
    /// sent before its answer.
    pub(crate) fn roundtrip(&mut self) -> Result<()> {
        let callback = self.new_id();
        self.send(connection::sync(self.object, callback))?;
        let deadline = timing::deadline(timing::EIS_REPLY);
        loop {
            let message = self
                .next_message(deadline)?
                .ok_or_else(|| no_answer("ei_connection.sync"))?;
            if message.object != callback {
                self.handle(&message)?;
            } else if connection::is_done(&message.bytes) == Some(true) {
                self.unconfirmed.clear();
                return Ok(());
            }
        }
    }

    /// The device `choose` picks, once the server has resumed it: the server drops events from a
    /// paused device. `choose` picks again after each event, so a device the server removes gives
    /// way to its replacement, as `KWin` and mutter replace the keyboard for a new keymap. Read the
    /// device's keymap and regions only after this. With no device to pick until the wait ends,
    /// the server took away what the session was made with: [`Error::Disconnected`], so the next
    /// call connects again.
    pub(crate) fn resumed(
        &mut self,
        capability: Capability,
        choose: impl Fn(&Self) -> Option<u64>,
    ) -> Result<u64> {
        let deadline = timing::deadline(timing::DEVICE_RESUME);
        loop {
            let chosen = choose(self);
            if let Some(id) =
                chosen.filter(|&id| self.device(id).is_some_and(|device| device.resumed))
            {
                return Ok(id);
            }
            let Some(message) = self.next_message(deadline)? else {
                return Err(match chosen {
                    Some(_) => Error::Blocked(Blocked::InputPaused),
                    None => removed(capability),
                });
            };
            self.handle(&message)?;
        }
    }

    /// The server disconnects a client that sends events outside an emulation.
    pub(crate) fn start_emulating(&mut self, id: u64) -> Result<()> {
        let sequence = self.sequence.wrapping_add(1);
        let last_serial = self.last_serial;
        match self.device_mut(id) {
            Some(device) if !device.emulating => device.emulating = true,
            Some(_) | None => return Ok(()),
        }
        self.sequence = sequence;
        self.send(device::start_emulating(id, last_serial, sequence))
    }

    pub(crate) fn stop_emulating(&mut self, id: u64) -> Result<()> {
        let last_serial = self.last_serial;
        match self.device_mut(id) {
            Some(device) if device.emulating => device.emulating = false,
            Some(_) | None => return Ok(()),
        }
        self.send(device::stop_emulating(id, last_serial))
    }

    /// Sends `event` in a frame of its own: the server applies a frame's events together, so a
    /// press and a release of one key in one frame would cancel out.
    pub(crate) fn send_frame(&mut self, id: u64, event: Option<Vec<u8>>) -> Result<()> {
        if let Some(header) = event.as_deref().and_then(wire::read_header) {
            self.sent_to(header.object);
        }
        self.sent_to(id);
        self.send(event)?;
        let micros = letme_sys::monotonic_micros();
        self.send(device::frame(id, self.last_serial, micros))
    }

    fn handshake(&mut self, name: &str) -> Result<()> {
        let deadline = timing::deadline(timing::EIS_REPLY);
        while !matches!(
            self.handshake_event(deadline)?,
            handshake::Event::HandshakeVersion(_)
        ) {}
        self.send(handshake::handshake_version(1))?;
        self.send(handshake::context_type_sender())?;
        self.send(handshake::name(name))?;
        for interface in Interface::ANNOUNCED {
            self.send(handshake::interface_version(interface))?;
        }
        self.send(handshake::finish())?;
        loop {
            if let handshake::Event::Connection {
                serial, connection, ..
            } = self.handshake_event(deadline)?
            {
                self.last_serial = serial;
                self.object = connection;
                return Ok(());
            }
        }
    }

    fn handshake_event(&mut self, deadline: Instant) -> Result<handshake::Event> {
        loop {
            let message = self
                .next_message(deadline)?
                .ok_or_else(|| no_answer("the handshake"))?;
            if message.object == handshake::ID {
                return handshake::event(&message.bytes).ok_or_else(unreadable);
            }
        }
    }

    fn handle(&mut self, message: &Message) -> Result<()> {
        let (object, bytes) = (message.object, message.bytes.as_slice());
        if object == self.object {
            return self.connection_event(bytes);
        }
        if self.seats.iter().any(|&(seat, _)| seat == object) {
            return self.seat_event(object, bytes);
        }
        if self.device(object).is_some() {
            return self.device_event(object, bytes);
        }
        let owner = self.devices.iter().find_map(|device| {
            let (interface, _) = device
                .interfaces
                .iter()
                .find(|&&(_, known)| known == object)?;
            Some((device.id, *interface))
        });
        match owner {
            Some((device, interface)) => self.input_event(device, interface, object, bytes),
            None => Ok(()),
        }
    }

    fn connection_event(&mut self, bytes: &[u8]) -> Result<()> {
        match connection::event(bytes).ok_or_else(unreadable)? {
            connection::Event::Disconnected { explanation, .. } => {
                let message = if explanation.is_empty() {
                    "the EIS server ended the connection".to_owned()
                } else {
                    format!("the EIS server ended the connection: {explanation}")
                };
                let error = io::Error::new(io::ErrorKind::ConnectionAborted, message);
                return Err(Error::Disconnected(error));
            }
            connection::Event::Seat { seat, .. } => self.seats.push((seat, 0)),
            connection::Event::InvalidObject { serial, object } => {
                self.last_serial = serial;
                if self.unconfirmed.contains(&object) {
                    // Later `invalid_object`s for the same events must not fail the next call.
                    self.unconfirmed.clear();
                    return Err(Error::Protocol(ProtocolError::new(
                        "the EIS server dropped the events letme sent to a device it removed",
                    )));
                }
            }
            connection::Event::Ping { pingpong } => return self.send(connection::pong(pingpong)),
            connection::Event::Other => {}
        }
        Ok(())
    }

    fn seat_event(&mut self, id: u64, bytes: &[u8]) -> Result<()> {
        match seat::event(bytes).ok_or_else(unreadable)? {
            seat::Event::Capability { mask, interface } => {
                let wanted = INPUT.iter().any(|known| known.name() == interface);
                let seats = self.seats.iter_mut().filter(|(seat, _)| *seat == id);
                for (_, offered) in seats.filter(|_| wanted) {
                    *offered |= mask;
                }
            }
            seat::Event::Done => {
                self.seat_described = true;
                let mask = self.seats.iter().find(|(seat, _)| *seat == id);
                if let Some(&(_, mask)) = mask.filter(|&&(_, mask)| mask != 0) {
                    return self.send(seat::bind(id, mask));
                }
            }
            seat::Event::Device { device, version } => {
                self.devices.push(Device::new(device, version));
            }
            seat::Event::Destroyed { serial } => {
                self.last_serial = serial;
                self.seats.retain(|&(seat, _)| seat != id);
            }
            seat::Event::Other => {}
        }
        Ok(())
    }

    fn device_event(&mut self, id: u64, bytes: &[u8]) -> Result<()> {
        let event = device::event(bytes).ok_or_else(unreadable)?;
        let Some(device) = self.device_mut(id) else {
            return Ok(());
        };
        let serial = match event {
            device::Event::Destroyed { serial } => {
                self.devices.retain(|known| known.id != id);
                Some(serial)
            }
            device::Event::Region(region) => {
                device.regions.push(region);
                None
            }
            device::Event::Interface {
                object, interface, ..
            } => {
                let known = Interface::from_name(&interface).filter(|known| INPUT.contains(known));
                device.interfaces.extend(known.map(|known| (known, object)));
                None
            }
            device::Event::Done => return self.device_done(id),
            device::Event::Resumed { serial } => {
                device.resumed = true;
                Some(serial)
            }
            device::Event::Paused { serial } => {
                device.resumed = false;
                device.emulating = false;
                Some(serial)
            }
            device::Event::Other => None,
        };
        self.last_serial = serial.unwrap_or(self.last_serial);
        Ok(())
    }

    /// From version 3 the server resumes a device only once the client says it is ready.
    fn device_done(&mut self, id: u64) -> Result<()> {
        let Some(device) = self.device_mut(id) else {
            return Ok(());
        };
        device.done = true;
        if device.version < 3 {
            return Ok(());
        }
        self.send(device::ready(id))
    }

    fn input_event(
        &mut self,
        id: u64,
        interface: Interface,
        object: u64,
        bytes: &[u8],
    ) -> Result<()> {
        let event = if interface == Interface::Keyboard {
            input::keyboard_event(bytes)
        } else {
            input::event(bytes)
        };
        let event = event.ok_or_else(unreadable)?;
        let keymap = match event {
            input::Event::Keymap { size, xkb } => {
                Some(read_keymap(self.fds.pop_front(), size, xkb))
            }
            input::Event::Destroyed { .. }
            | input::Event::Modifiers { .. }
            | input::Event::Other => None,
        };
        let Some(device) = self.device_mut(id) else {
            return Ok(());
        };
        let serial = match event {
            input::Event::Destroyed { serial } => {
                device.interfaces.retain(|&(_, known)| known != object);
                Some(serial)
            }
            input::Event::Modifiers { serial, modifiers } => {
                device.modifiers = modifiers;
                Some(serial)
            }
            input::Event::Keymap { .. } | input::Event::Other => None,
        };
        if let Some(layout) = keymap {
            device.layout = layout;
        }
        self.last_serial = serial.unwrap_or(self.last_serial);
        Ok(())
    }

    fn device_mut(&mut self, id: u64) -> Option<&mut Device> {
        self.devices.iter_mut().find(|device| device.id == id)
    }

    fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = id.saturating_add(1);
        id
    }

    fn sent_to(&mut self, object: u64) {
        if !self.unconfirmed.contains(&object) {
            self.unconfirmed.push(object);
        }
    }

    /// `None` is a request too long to build.
    fn send(&mut self, request: Option<Vec<u8>>) -> Result<()> {
        let request = request.ok_or_else(|| {
            Error::Protocol(ProtocolError::new("an ei message cannot be this long"))
        })?;
        letme_sys::send_all(&self.stream, &request).map_err(Error::Disconnected)
    }

    /// The next whole message, or `None` when `deadline` passes first.
    fn next_message(&mut self, deadline: Instant) -> Result<Option<Message>> {
        if !self.fill(wire::HEADER, deadline)? {
            return Ok(None);
        }
        let header = wire::read_header(&self.buffer).ok_or_else(unreadable)?;
        if !self.fill(header.length, deadline)? {
            return Ok(None);
        }
        let bytes = self.buffer.drain(..header.length).collect();
        Ok(Some(Message {
            object: header.object,
            bytes,
        }))
    }

    /// The descriptors that come with the bytes wait in order for the events that carry them.
    fn fill(&mut self, length: usize, deadline: Instant) -> Result<bool> {
        let socket = &self.stream;
        let mut fds = Vec::new();
        let filled = stream::fill(socket, &mut self.buffer, length, Some(deadline), |chunk| {
            letme_sys::recv_with_fds(socket, chunk, &mut fds)
        });
        self.fds.extend(fds);
        filled
    }
}

/// The keymap in `fd`, read without mapping it: `letme` has no `unsafe`.
fn read_keymap(fd: Option<OwnedFd>, size: u32, xkb: bool) -> Layout {
    let Some(fd) = fd.filter(|_| xkb && size <= MAX_KEYMAP) else {
        return Layout::Unreadable;
    };
    let Ok(length) = usize::try_from(size) else {
        return Layout::Unreadable;
    };
    let mut text = vec![0; length];
    if File::from(fd).read_exact_at(&mut text, 0).is_err() {
        return Layout::Unreadable;
    }
    CompiledKeymap::parse(&String::from_utf8_lossy(&text))
        .map_or(Layout::Unreadable, Layout::Compiled)
}

fn unreadable() -> Error {
    Error::Protocol(ProtocolError::new(
        "the EIS server sent a message letme cannot read",
    ))
}

/// The server removed the devices of `capability` and gave no others.
pub(crate) fn removed(capability: Capability) -> Error {
    let message = format!("the EIS server removed letme's {capability} and gave it no other");
    Error::Disconnected(io::Error::new(io::ErrorKind::ConnectionAborted, message))
}

fn no_answer(step: &str) -> Error {
    Error::Protocol(ProtocolError::new(format!(
        "the EIS server did not answer {step}"
    )))
}

#[cfg(test)]
mod tests {
    use super::super::fake_server::{
        self, CONNECTION, KEYBOARD, KEYBOARD_DEVICE, POINTER_DEVICE, Reply, SEAT, Setup, message,
    };
    use super::*;
    use std::thread;

    const US: &str = include_str!("../../proto/xkb/fixtures/us.xkb");

    fn open(setup: Setup) -> (Connection, fake_server::Log) {
        let (stream, log) = fake_server::serve(setup);
        (Connection::open(stream, "letme-test").unwrap(), log)
    }

    #[test]
    fn the_handshake_announces_a_sender_by_name_and_every_interface() {
        let (_connection, log) = open(Setup::default());
        let mut expected = vec![0, 2, 3];
        expected.extend([4; Interface::ANNOUNCED.len()]);
        expected.push(1);
        assert_eq!(log.opcodes(handshake::ID), expected);
        let requests = log.requests();
        let name = requests.iter().find(|request| request.is(0, 3)).unwrap();
        assert_eq!(name.args().string().as_deref(), Some("letme-test"));
        let context = requests.iter().find(|request| request.is(0, 2)).unwrap();
        assert_eq!(context.args().uint(), Some(2));
    }

    #[test]
    fn a_socket_handed_over_non_blocking_waits_for_a_server_that_falls_behind() {
        let (stream, _log) = fake_server::serve_with(Setup::default(), |request, _| {
            if request.is(KEYBOARD_DEVICE, 1) {
                thread::sleep(timing::EIS_SERVER_STALL);
            }
            Reply::default()
        });
        stream.set_nonblocking(true).unwrap();
        let mut connection = Connection::open(stream, "letme-test").unwrap();
        connection.start_emulating(KEYBOARD_DEVICE).unwrap();
        for _ in 0..20_000 {
            let key = input::key(KEYBOARD, 30, input::State::Pressed);
            connection.send_frame(KEYBOARD_DEVICE, key).unwrap();
        }
    }

    #[test]
    fn a_seat_is_bound_for_every_input_capability_it_offers() {
        let (connection, log) = open(Setup::default());
        let requests = log.requests();
        let bind = requests.iter().find(|request| request.is(SEAT, 1)).unwrap();
        assert_eq!(bind.args().uint64(), Some(31));
        assert_eq!(connection.devices().len(), 3);
        let keyboard = connection.device(KEYBOARD_DEVICE).unwrap();
        assert_eq!(keyboard.object(Interface::Keyboard), Some(KEYBOARD));
    }

    #[test]
    fn a_seat_that_comes_after_the_first_answer_is_still_bound() {
        let setup = Setup {
            late_seat: true,
            ..Setup::default()
        };
        let (connection, log) = open(setup);
        assert_eq!(log.opcodes(SEAT), [1]);
        assert_eq!(connection.devices().len(), 3);
    }

    #[test]
    fn a_device_from_version_3_resumes_once_told_ready() {
        let (mut connection, log) = open(Setup::default());
        connection.roundtrip().unwrap();
        assert!(log.opcodes(KEYBOARD_DEVICE).contains(&4));
        assert!(connection.device(KEYBOARD_DEVICE).unwrap().resumed);
    }

    #[test]
    fn a_device_before_version_3_resumes_without_being_told_ready() {
        let setup = Setup {
            device_version: 2,
            ..Setup::default()
        };
        let (mut connection, log) = open(setup);
        connection.roundtrip().unwrap();
        assert!(!log.opcodes(KEYBOARD_DEVICE).contains(&4));
        assert!(connection.device(KEYBOARD_DEVICE).unwrap().resumed);
    }

    #[test]
    fn a_keymap_is_read_from_its_descriptor() {
        let setup = Setup {
            keymap: Some(US.to_owned()),
            ..Setup::default()
        };
        let (connection, _log) = open(setup);
        let layout = &connection.device(KEYBOARD_DEVICE).unwrap().layout;
        assert!(matches!(layout, Layout::Compiled(_)), "{layout:?}");
    }

    #[test]
    fn a_keymap_that_is_not_xkb_text_is_unreadable() {
        let setup = Setup {
            keymap: Some("not a keymap".to_owned()),
            ..Setup::default()
        };
        let (connection, _log) = open(setup);
        let layout = &connection.device(KEYBOARD_DEVICE).unwrap().layout;
        assert!(matches!(layout, Layout::Unreadable), "{layout:?}");
    }

    #[test]
    fn a_ping_is_answered() {
        const PINGPONG: u64 = 0xff00_0000_0000_0099;
        let mut pinged = false;
        let (stream, log) = fake_server::serve_with(Setup::default(), move |request, _| {
            if !request.is(CONNECTION, 0) || pinged {
                return Reply::default();
            }
            pinged = true;
            Reply::of(vec![message(CONNECTION, 3, |args| {
                args.object(PINGPONG).uint(1);
            })])
        });
        let mut connection = Connection::open(stream, "letme-test").unwrap();
        connection.roundtrip().unwrap();
        assert_eq!(log.opcodes(PINGPONG), [0]);
    }

    #[test]
    fn a_disconnect_ends_the_connection_with_its_explanation() {
        let mut syncs = 0;
        let (stream, _log) = fake_server::serve_with(Setup::default(), move |request, _| {
            syncs += usize::from(request.is(CONNECTION, 0));
            if syncs < 3 {
                return Reply::default();
            }
            Reply::of(vec![message(CONNECTION, 0, |args| {
                args.uint(9).uint(1).string("the session ended");
            })])
        });
        let mut connection = Connection::open(stream, "letme-test").unwrap();
        let error = connection.roundtrip().unwrap_err();
        assert!(matches!(&error, Error::Disconnected(_)), "{error:?}");
        let reason = std::error::Error::source(&error).unwrap().to_string();
        assert!(reason.ends_with("the session ended"), "{reason}");
    }

    #[test]
    fn a_ready_for_a_device_the_server_removed_is_no_error() {
        let (stream, _log) = fake_server::serve_with(Setup::default(), |request, _| {
            if !request.is(KEYBOARD_DEVICE, 4) {
                return Reply::default();
            }
            Reply::of(vec![fake_server::invalid_object(KEYBOARD_DEVICE)])
        });
        let mut connection = Connection::open(stream, "letme-test").unwrap();
        connection.roundtrip().unwrap();
    }

    #[test]
    fn a_server_that_ends_the_connection_during_setup_refuses_the_client() {
        let (stream, _log) = fake_server::serve_with(Setup::default(), |request, _| {
            if !request.is(0, 1) {
                return Reply::default();
            }
            Reply::of(vec![message(CONNECTION, 0, |args| {
                args.uint(0).uint(2).string("");
            })])
        });
        let error = Connection::open(stream, "letme-test").err().unwrap();
        assert!(matches!(error, Error::Connect(_)), "{error:?}");
    }

    #[test]
    fn emulation_starts_once_and_each_start_counts_up() {
        let (mut connection, log) = open(Setup::default());
        connection.start_emulating(POINTER_DEVICE).unwrap();
        connection.start_emulating(POINTER_DEVICE).unwrap();
        connection.stop_emulating(POINTER_DEVICE).unwrap();
        connection.stop_emulating(POINTER_DEVICE).unwrap();
        connection.start_emulating(POINTER_DEVICE).unwrap();
        connection.roundtrip().unwrap();
        let requests = log.requests();
        let sequences: Vec<u32> = requests
            .iter()
            .filter(|request| request.is(POINTER_DEVICE, 1))
            .map(|request| {
                let mut args = request.args();
                args.uint();
                args.uint().unwrap()
            })
            .collect();
        assert_eq!(sequences, [1, 2]);
        let stops = log
            .opcodes(POINTER_DEVICE)
            .iter()
            .filter(|&&op| op == 2)
            .count();
        assert_eq!(stops, 1);
    }

    #[test]
    fn a_device_that_stays_paused_is_input_paused_after_the_wait() {
        let setup = Setup {
            resume: false,
            ..Setup::default()
        };
        let (mut connection, _log) = open(setup);
        let start = Instant::now();
        let error = connection
            .resumed(Capability::Keyboard, |_| Some(KEYBOARD_DEVICE))
            .unwrap_err();
        assert!(start.elapsed() >= timing::DEVICE_RESUME);
        assert!(
            matches!(error, Error::Blocked(Blocked::InputPaused)),
            "{error:?}"
        );
    }

    #[test]
    fn a_device_that_pauses_drops_out_of_its_emulation() {
        let (stream, _log) = fake_server::serve_with(Setup::default(), |request, _| {
            if !request.is(KEYBOARD_DEVICE, 1) {
                return Reply::default();
            }
            Reply::of(vec![fake_server::serial_event(KEYBOARD_DEVICE, 8)])
        });
        let mut connection = Connection::open(stream, "letme-test").unwrap();
        connection
            .resumed(Capability::Keyboard, |_| Some(KEYBOARD_DEVICE))
            .unwrap();
        connection.start_emulating(KEYBOARD_DEVICE).unwrap();
        connection.roundtrip().unwrap();
        let device = connection.device(KEYBOARD_DEVICE).unwrap();
        assert!(!device.resumed && !device.emulating);
    }
}
