//! A compositor on the other end of a socket pair. It records each request and the files that
//! came with them, answers `wl_display.sync`, and answers other requests as a test scripts it.
//! Its data control compositor listens on a socket file, for the clipboard owner thread's own
//! connection.
#![expect(
    clippy::arithmetic_side_effects,
    reason = "test code: a length that overflows fails the test, as it should"
)]

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::{env, process, thread};

use super::Connection;
use super::connection::Event;
use crate::backend::sync::lock;
use crate::proto::wayland::{display, interface};
use crate::proto::wire::{self, ArgReader, Args, read_header, read_message};

#[derive(Debug, Clone)]
pub(crate) struct Request {
    pub(crate) object: u32,
    pub(crate) opcode: u16,
    pub(crate) bytes: Vec<u8>,
}

impl Request {
    pub(crate) fn args(&self) -> ArgReader<'_> {
        read_message(&self.bytes).unwrap().1
    }

    /// The argument at `index`, read as one 32-bit word.
    pub(crate) fn word(&self, index: usize) -> u32 {
        let start = wire::HEADER + 4 * index;
        u32::from_ne_bytes(self.bytes[start..start + 4].try_into().unwrap())
    }
}

/// What the server received so far.
#[derive(Debug, Clone, Default)]
pub(crate) struct Log {
    requests: Arc<Mutex<Vec<Request>>>,
    files: Arc<Mutex<Vec<File>>>,
}

impl Log {
    pub(crate) fn requests(&self) -> Vec<Request> {
        lock(&self.requests).clone()
    }

    /// The text of each file received that holds one, in order. A pipe holds none.
    pub(crate) fn files(&self) -> Vec<String> {
        lock(&self.files)
            .iter_mut()
            .filter_map(|file| {
                file.seek(SeekFrom::Start(0)).ok()?;
                let mut text = String::new();
                file.read_to_string(&mut text).ok()?;
                Some(text)
            })
            .collect()
    }

    /// The last file received, which the server then no longer holds open.
    pub(crate) fn take_last_file(&self) -> Option<File> {
        lock(&self.files).pop()
    }
}

/// A connection to a server that answers only `wl_display.sync`.
pub(crate) fn serve() -> (Connection, Log) {
    serve_with(|_, _| Vec::new())
}

/// A connection to a server that sends the events `answer` gives for each request.
pub(crate) fn serve_with(
    answer: impl FnMut(&Request, &Log) -> Vec<Vec<u8>> + Send + 'static,
) -> (Connection, Log) {
    let (client, server) = UnixStream::pair().unwrap();
    let log = Log::default();
    let recorder = log.clone();
    thread::spawn(move || run(&server, &recorder, answer));
    (Connection::from_stream(client), log)
}

/// A compositor on a socket file, for every connection [`Connection::open`] makes, the clipboard
/// owner thread's too. It offers a seat and ext data control, and keeps the selection: a
/// `set_selection` cancels the source it replaces, on that source's connection.
pub(crate) struct DataControlServer {
    pub(crate) socket: PathBuf,
    /// The connection and the source that hold the selection.
    selection: Arc<Mutex<Option<(UnixStream, u32)>>>,
}

/// The object [`Connection::open`] gets the registry as: the first id after the display's.
const REGISTRY: u32 = 2;

impl DataControlServer {
    pub(crate) fn start(name: &str) -> Self {
        let dir = env::temp_dir().join(format!("letme-wayland-{}-{name}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("wayland-0");
        let _stale = fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).unwrap();
        let selection = Arc::default();
        let shared = Arc::clone(&selection);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                let answer = selecting(stream.try_clone().unwrap(), Arc::clone(&shared));
                thread::spawn(move || run(&stream, &Log::default(), answer));
            }
        });
        Self { socket, selection }
    }

    pub(crate) fn has_selection(&self) -> bool {
        lock(&self.selection).is_some()
    }
}

/// One connection's answers: the globals, and the selection its devices set.
fn selecting(
    stream: UnixStream,
    selection: Arc<Mutex<Option<(UnixStream, u32)>>>,
) -> impl FnMut(&Request, &Log) -> Vec<Vec<u8>> + Send + 'static {
    let offered = [
        (1, interface::SEAT),
        (2, interface::EXT_DATA_CONTROL_MANAGER),
    ];
    let (mut manager, mut devices) = (None, Vec::new());
    move |request, _| {
        if let Some((2, id)) = bound(request, REGISTRY) {
            manager = Some(id);
        } else if Some(request.object) == manager && request.opcode == 1 {
            devices.push(request.word(0));
        } else if devices.contains(&request.object) && request.opcode == 0 {
            let source = request.word(0);
            let mut selection = lock(&selection);
            if let Some((mut owner, replaced)) = selection.take() {
                let _gone = owner.write_all(&uints(replaced, 1, &[]));
            }
            *selection = (source != 0).then(|| (stream.try_clone().unwrap(), source));
        }
        globals(request, &offered)
    }
}

/// The `wl_registry.global` events that answer `wl_display.get_registry`, one per name and
/// interface.
pub(crate) fn globals(request: &Request, offered: &[(u32, (&str, u32))]) -> Vec<Vec<u8>> {
    if request.object != display::ID || request.opcode != 1 {
        return Vec::new();
    }
    globals_of(request.word(0), offered)
}

/// A `wl_registry.global` event on `registry` for each name and interface.
pub(crate) fn globals_of(registry: u32, offered: &[(u32, (&str, u32))]) -> Vec<Vec<u8>> {
    offered
        .iter()
        .map(|&(name, (interface, version))| {
            message(registry, 0, |args| {
                args.uint(name).string(interface).uint(version);
            })
        })
        .collect()
}

/// The name a `wl_registry.bind` to `registry` bound, and the object it created.
pub(crate) fn bound(request: &Request, registry: u32) -> Option<(u32, u32)> {
    if request.object != registry || request.opcode != 0 {
        return None;
    }
    let mut args = request.args();
    let name = args.uint()?;
    args.string()?;
    args.uint()?;
    Some((name, args.uint()?))
}

pub(crate) fn message(object: u32, opcode: u16, build: impl FnOnce(&mut Args)) -> Vec<u8> {
    wire::request(object, opcode, build).unwrap()
}

/// A message whose arguments are all 32-bit words.
pub(crate) fn uints(object: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
    message(object, opcode, |args| {
        for &word in words {
            args.uint(word);
        }
    })
}

pub(crate) fn event(object: u32, opcode: u16, build: impl FnOnce(&mut Args)) -> Event {
    Event {
        object,
        bytes: message(object, opcode, build),
    }
}

fn run(mut server: &UnixStream, log: &Log, mut answer: impl FnMut(&Request, &Log) -> Vec<Vec<u8>>) {
    let mut buffer = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let mut fds = Vec::new();
        match letme_sys::recv_with_fds(server, &mut chunk, &mut fds) {
            Ok(0) | Err(_) => return,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
        }
        lock(&log.files).extend(fds.into_iter().map(File::from));
        while let Some(request) = next_request(&mut buffer) {
            lock(&log.requests).push(request.clone());
            let mut events = answer(&request, log);
            if request.object == display::ID && request.opcode == 0 {
                events.extend(sync_answer(request.word(0)));
            }
            if server.write_all(&events.concat()).is_err() {
                return;
            }
        }
    }
}

fn next_request(buffer: &mut Vec<u8>) -> Option<Request> {
    let header = read_header(buffer).filter(|header| buffer.len() >= header.size)?;
    Some(Request {
        object: header.object,
        opcode: header.opcode,
        bytes: buffer.drain(..header.size).collect(),
    })
}

/// `wl_callback.done`, then `wl_display.delete_id` for the callback, as a compositor answers.
fn sync_answer(callback: u32) -> [Vec<u8>; 2] {
    [
        message(callback, 0, |args| {
            args.uint(0);
        }),
        message(display::ID, 1, |args| {
            args.uint(callback);
        }),
    ]
}
