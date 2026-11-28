//! An EIS server on the other end of a socket pair, set up as libei's demo server is: one seat
//! whose bind gives a keyboard device, a pointer device that moves by deltas, one that moves
//! within a region, and a text device when the setup asks for one. It records each request,
//! answers the handshake and `ei_connection.sync`, resumes a device once the client is ready, and
//! sends what a test adds.

use std::io::Write;
use std::mem;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::backend::sync::lock;
use crate::proto::ei::wire::{self, ArgReader, Args, read_header, read_message};

pub(crate) const CONNECTION: u64 = 0xff00_0000_0000_0000;
pub(crate) const SEAT: u64 = 0xff00_0000_0000_0001;
pub(crate) const KEYBOARD_DEVICE: u64 = 0xff00_0000_0000_0010;
pub(crate) const KEYBOARD: u64 = 0xff00_0000_0000_0011;
pub(crate) const POINTER_DEVICE: u64 = 0xff00_0000_0000_0020;
pub(crate) const POINTER: u64 = 0xff00_0000_0000_0021;
pub(crate) const POINTER_BUTTON: u64 = 0xff00_0000_0000_0022;
pub(crate) const POINTER_SCROLL: u64 = 0xff00_0000_0000_0023;
pub(crate) const ABSOLUTE_DEVICE: u64 = 0xff00_0000_0000_0030;
pub(crate) const ABSOLUTE: u64 = 0xff00_0000_0000_0031;
pub(crate) const ABSOLUTE_BUTTON: u64 = 0xff00_0000_0000_0032;
pub(crate) const ABSOLUTE_SCROLL: u64 = 0xff00_0000_0000_0033;
pub(crate) const TEXT_DEVICE: u64 = 0xff00_0000_0000_0040;
pub(crate) const TEXT: u64 = 0xff00_0000_0000_0041;

/// The capability masks the seat offers, one bit per interface.
const CAPABILITIES: [(u64, &str); 5] = [
    (1, "ei_pointer"),
    (2, "ei_pointer_absolute"),
    (4, "ei_scroll"),
    (8, "ei_button"),
    (16, "ei_keyboard"),
];
const TEXT_CAPABILITY: (u64, &str) = (32, "ei_text");

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) object: u64,
    pub(crate) opcode: u32,
    pub(crate) bytes: Vec<u8>,
}

impl Request {
    pub(crate) fn args(&self) -> ArgReader<'_> {
        read_message(&self.bytes).unwrap().1
    }

    pub(crate) fn is(&self, object: u64, opcode: u32) -> bool {
        self.object == object && self.opcode == opcode
    }
}

/// What the server received so far.
#[derive(Debug, Clone, Default)]
pub(crate) struct Log {
    requests: Arc<Mutex<Vec<Request>>>,
}

impl Log {
    pub(crate) fn requests(&self) -> Vec<Request> {
        lock(&self.requests).clone()
    }

    /// Each key the client sent: evdev code and whether it was a press.
    pub(crate) fn keys(&self) -> Vec<(u32, bool)> {
        self.requests()
            .iter()
            .filter(|request| request.is(KEYBOARD, 1))
            .map(|request| {
                let mut args = request.args();
                (args.uint().unwrap(), args.uint() == Some(1))
            })
            .collect()
    }

    /// Each keysym the client sent on the text device, and whether it was a press.
    pub(crate) fn keysyms(&self) -> Vec<(u32, bool)> {
        self.requests()
            .iter()
            .filter(|request| request.is(TEXT, 1))
            .map(|request| {
                let mut args = request.args();
                (args.uint().unwrap(), args.uint() == Some(1))
            })
            .collect()
    }

    pub(crate) fn opcodes(&self, object: u64) -> Vec<u32> {
        let requests = self.requests();
        let on_object = requests.iter().filter(|request| request.object == object);
        on_object.map(|request| request.opcode).collect()
    }
}

/// What the server sends.
#[derive(Debug, Clone)]
pub(crate) struct Setup {
    /// The keyboard's keymap; `None` sends none.
    pub(crate) keymap: Option<String>,
    /// From 3, a device waits for the client's `ready`.
    pub(crate) device_version: u32,
    /// Whether a device resumes once ready.
    pub(crate) resume: bool,
    /// Whether the seat comes only after the answer to the first `ei_connection.sync`, as
    /// libei 1.6.0's demo server sends it.
    pub(crate) late_seat: bool,
    /// Whether the seat offers `ei_text`, as `KWin` and the demo server do and mutter does not.
    pub(crate) text: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            keymap: None,
            device_version: 3,
            resume: true,
            late_seat: false,
            text: false,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Reply {
    pub(crate) events: Vec<Vec<u8>>,
    pub(crate) fds: Vec<OwnedFd>,
    /// Events after the others, and after the answer when the request is
    /// `ei_connection.sync`: the client reads them only after its roundtrip.
    pub(crate) later: Vec<Vec<u8>>,
}

impl Reply {
    pub(crate) fn of(events: Vec<Vec<u8>>) -> Self {
        Self {
            events,
            ..Self::default()
        }
    }

    pub(crate) fn later(events: Vec<Vec<u8>>) -> Self {
        Self {
            later: events,
            ..Self::default()
        }
    }
}

/// The client's end of a connection to a server that sends what `setup` says, and what `extra`
/// gives for each request after that.
pub(crate) fn serve_with(
    setup: Setup,
    extra: impl FnMut(&Request, &Log) -> Reply + Send + 'static,
) -> (UnixStream, Log) {
    let (client, server) = UnixStream::pair().unwrap();
    (client, serve_on(server, setup, extra))
}

/// [`serve_with`] on `server`, such as a connection a test accepted.
pub(crate) fn serve_on(
    server: UnixStream,
    setup: Setup,
    extra: impl FnMut(&Request, &Log) -> Reply + Send + 'static,
) -> Log {
    let log = Log::default();
    let recorder = log.clone();
    thread::spawn(move || run(&server, &setup, &recorder, extra));
    log
}

pub(crate) fn serve(setup: Setup) -> (UnixStream, Log) {
    serve_with(setup, |_, _| Reply::default())
}

pub(crate) fn message(object: u64, opcode: u32, build: impl FnOnce(&mut Args)) -> Vec<u8> {
    wire::request(object, opcode, build).unwrap()
}

/// An event whose only argument is a serial.
pub(crate) fn serial_event(object: u64, opcode: u32) -> Vec<u8> {
    message(object, opcode, |args| {
        args.uint(100);
    })
}

/// `ei_connection.invalid_object`: the server dropped a request to `object`.
pub(crate) fn invalid_object(object: u64) -> Vec<u8> {
    message(CONNECTION, 2, |args| {
        args.uint(100).uint64(object);
    })
}

fn run(
    mut server: &UnixStream,
    setup: &Setup,
    log: &Log,
    mut extra: impl FnMut(&Request, &Log) -> Reply,
) {
    let version = message(0, 0, |args| {
        args.uint(1);
    });
    if server.write_all(&version).is_err() {
        return;
    }
    let mut buffer = Vec::new();
    let mut chunk = [0; 4096];
    let mut seat_to_come = setup.late_seat;
    loop {
        let mut fds = Vec::new();
        match letme_sys::recv_with_fds(server, &mut chunk, &mut fds) {
            Ok(0) | Err(_) => return,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
        }
        while let Some(request) = next_request(&mut buffer) {
            lock(&log.requests).push(request.clone());
            let mut reply = answer(setup, &request);
            let more = extra(&request, log);
            reply.events.extend(more.events);
            reply.fds.extend(more.fds);
            let sync = request.is(CONNECTION, 0);
            if sync {
                reply.events.push(done(&request));
            }
            reply.events.extend(more.later);
            if sync && mem::take(&mut seat_to_come) {
                reply.events.extend(seat(setup));
            }
            if send(server, &reply).is_err() {
                return;
            }
        }
    }
}

/// `ei_callback.done` for the callback of `ei_connection.sync`.
fn done(sync: &Request) -> Vec<u8> {
    let callback = sync.args().object().unwrap();
    message(callback, 0, |args| {
        args.uint64(0);
    })
}

fn send(mut server: &UnixStream, reply: &Reply) -> std::io::Result<()> {
    let bytes = reply.events.concat();
    let fds: Vec<_> = reply.fds.iter().map(AsFd::as_fd).collect();
    let sent = letme_sys::send_with_fds(server, &bytes, &fds)?;
    server.write_all(&bytes[sent..])
}

fn answer(setup: &Setup, request: &Request) -> Reply {
    if request.is(0, 1) {
        let connection = message(0, 2, |args| {
            args.uint(1).object(CONNECTION).uint(1);
        });
        let mut events = vec![connection];
        if !setup.late_seat {
            events.extend(seat(setup));
        }
        return Reply::of(events);
    }
    if request.is(SEAT, 1) {
        let mask = request.args().uint64().unwrap();
        return devices(setup, mask);
    }
    let ready = [
        KEYBOARD_DEVICE,
        POINTER_DEVICE,
        ABSOLUTE_DEVICE,
        TEXT_DEVICE,
    ]
    .iter()
    .any(|&device| request.is(device, 4));
    if ready && setup.resume {
        return Reply::of(vec![serial_event(request.object, 7)]);
    }
    Reply::default()
}

fn seat(setup: &Setup) -> Vec<Vec<u8>> {
    let mut events = vec![
        message(CONNECTION, 1, |args| {
            args.object(SEAT).uint(1);
        }),
        message(SEAT, 1, |args| {
            args.string("default");
        }),
    ];
    let text = setup.text.then_some(TEXT_CAPABILITY);
    for (mask, interface) in CAPABILITIES.into_iter().chain(text) {
        events.push(message(SEAT, 2, |args| {
            args.uint64(mask).string(interface);
        }));
    }
    events.push(message(SEAT, 3, |_| {}));
    events
}

/// The devices for a bind of `mask`, each described and done.
fn devices(setup: &Setup, mask: u64) -> Reply {
    let mut reply = Reply::default();
    if mask & 16 != 0 {
        let keyboard = [(KEYBOARD, "ei_keyboard")];
        reply
            .events
            .extend(device(setup, KEYBOARD_DEVICE, &keyboard, false));
        if let Some(keymap) = &setup.keymap {
            let mut file = letme_sys::memfd(c"keymap").unwrap();
            file.write_all(keymap.as_bytes()).unwrap();
            let size = u32::try_from(keymap.len()).unwrap();
            let event = message(KEYBOARD, 1, |args| {
                args.uint(1).uint(size);
            });
            let done = reply.events.pop().unwrap();
            reply.events.extend([event, done]);
            reply.fds.push(OwnedFd::from(file));
        }
        reply
            .events
            .extend(resumed_without_ready(setup, KEYBOARD_DEVICE));
    }
    if mask & 1 != 0 {
        let relative = [
            (POINTER, "ei_pointer"),
            (POINTER_BUTTON, "ei_button"),
            (POINTER_SCROLL, "ei_scroll"),
        ];
        reply
            .events
            .extend(device(setup, POINTER_DEVICE, &relative, false));
        reply
            .events
            .extend(resumed_without_ready(setup, POINTER_DEVICE));
    }
    if mask & 2 != 0 {
        let absolute = [
            (ABSOLUTE, "ei_pointer_absolute"),
            (ABSOLUTE_BUTTON, "ei_button"),
            (ABSOLUTE_SCROLL, "ei_scroll"),
        ];
        reply
            .events
            .extend(device(setup, ABSOLUTE_DEVICE, &absolute, true));
        reply
            .events
            .extend(resumed_without_ready(setup, ABSOLUTE_DEVICE));
    }
    if mask & TEXT_CAPABILITY.0 != 0 {
        let text = [(TEXT, TEXT_CAPABILITY.1)];
        reply
            .events
            .extend(device(setup, TEXT_DEVICE, &text, false));
        reply
            .events
            .extend(resumed_without_ready(setup, TEXT_DEVICE));
    }
    reply
}

/// `ei_seat.device`, then the device's name, region, interfaces and `done`.
pub(crate) fn device(
    setup: &Setup,
    id: u64,
    interfaces: &[(u64, &str)],
    region: bool,
) -> Vec<Vec<u8>> {
    let mut events = vec![
        message(SEAT, 4, |args| {
            args.object(id).uint(setup.device_version);
        }),
        message(id, 1, |args| {
            args.string("test device");
        }),
    ];
    if region {
        events.push(message(id, 4, |args| {
            args.uint(0).uint(0).uint(1920).uint(1080).float(1.0);
        }));
    }
    for &(object, interface) in interfaces {
        events.push(message(id, 5, |args| {
            args.object(object).string(interface).uint(1);
        }));
    }
    events.push(message(id, 6, |_| {}));
    events
}

fn resumed_without_ready(setup: &Setup, id: u64) -> Option<Vec<u8>> {
    (setup.device_version < 3 && setup.resume).then(|| serial_event(id, 7))
}

fn next_request(buffer: &mut Vec<u8>) -> Option<Request> {
    let header = read_header(buffer).filter(|header| buffer.len() >= header.length)?;
    Some(Request {
        object: header.object,
        opcode: header.opcode,
        bytes: buffer.drain(..header.length).collect(),
    })
}
