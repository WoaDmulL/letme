//! A scripted X server on the other end of a socket pair, for what Xvfb never does on cue: an
//! error for one request, a window that closes mid-search, a late answer, half a packet. Its
//! selection server listens on a socket file, for the clipboard owner thread's own connection.
#![expect(
    clippy::arithmetic_side_effects,
    reason = "test code: a length that overflows fails the test, as it should"
)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::{env, fs, process, thread};

use super::{Connection, Settings};
use crate::backend::sync::lock;
use crate::proto::Writer;
use crate::proto::x11::{self as proto, Setup};

pub(crate) const ROOT: u32 = 0x100;
const INTERN_ATOM: u8 = 16;

/// A connection, and the server's end of it.
pub(crate) fn pair() -> (Connection, UnixStream) {
    let (client, server) = UnixStream::pair().unwrap();
    let setup = Setup {
        resource_id_base: 0x0040_0000,
        resource_id_mask: 0x001f_ffff,
        max_request_bytes: 0xffff * 4,
        min_keycode: 8,
        max_keycode: 255,
        roots: vec![ROOT],
    };
    (Connection::from_stream(client, setup), server)
}

/// A connection to a server on its own thread. The server interns atoms itself and passes every
/// other request to `answer`, which returns the bytes to send back: nothing for a request
/// without a reply.
pub(crate) fn serve(
    mut answer: impl FnMut(&Request, &mut Atoms) -> Vec<u8> + Send + 'static,
) -> Connection {
    let (connection, stream) = pair();
    thread::spawn(move || {
        let mut atoms = Atoms::default();
        let mut sequence: u16 = 0;
        let mut stream = BufReader::new(stream);
        while let Some(request) = next_request(&mut stream, &mut sequence) {
            let out = if request.opcode == INTERN_ATOM {
                intern(&request, &mut atoms)
            } else {
                answer(&request, &mut atoms)
            };
            if stream.get_mut().write_all(&out).is_err() {
                return;
            }
        }
    });
    connection
}

/// The settings of a server on a socket file, for every connection [`Connection::open`] makes,
/// the clipboard owner thread's too. It interns atoms, keeps the owner of each selection, and
/// sends `SelectionClear` to the owner a new one replaces. It answers `GetSelectionOwner` and
/// `GetInputFocus`, and no other request.
pub(crate) fn selection_server(name: &str) -> Settings {
    let dir = env::temp_dir().join(format!("letme-x11-{}-{name}", process::id()));
    fs::create_dir_all(&dir).unwrap();
    // A display that starts with `/` is a socket file, then `:` and the display number.
    let socket = dir.join("x:0");
    let _stale = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let selections = Arc::new(Mutex::new(Selections::default()));
    thread::spawn(move || {
        for (client, stream) in listener.incoming().enumerate() {
            let stream = stream.unwrap();
            lock(&selections).clients.push(stream.try_clone().unwrap());
            let selections = Arc::clone(&selections);
            thread::spawn(move || serve_selections(client, stream, &selections));
        }
    });
    Settings {
        display: socket.into_os_string().into_string().unwrap(),
        authority: None,
        hostname: Vec::new(),
    }
}

/// The ids of client `n` start at `(n + 1) * CLIENT_IDS`.
const CLIENT_IDS: u32 = 0x0040_0000;

#[derive(Default)]
struct Selections {
    atoms: Atoms,
    /// Each client's end of its connection, in the order they connected.
    clients: Vec<UnixStream>,
    owners: HashMap<u32, u32>,
}

/// Answers one client. Each answer goes out under the lock, so it cannot interleave with the
/// `SelectionClear` another client's request sends.
fn serve_selections(client: usize, stream: UnixStream, selections: &Mutex<Selections>) {
    let mut stream = BufReader::new(stream);
    let mut head = [0; 12];
    stream.read_exact(&mut head).unwrap();
    let name = usize::from(u16::from_le_bytes([head[6], head[7]]));
    let data = usize::from(u16::from_le_bytes([head[8], head[9]]));
    let mut authorization = vec![0; name.div_ceil(4) * 4 + data.div_ceil(4) * 4];
    stream.read_exact(&mut authorization).unwrap();
    lock(selections).send(client, &accepted_setup(client));
    let mut sequence: u16 = 0;
    while let Some(request) = next_request(&mut stream, &mut sequence) {
        let mut selections = lock(selections);
        let out = selections.answer(&request);
        selections.send(client, &out);
    }
}

impl Selections {
    fn send(&mut self, client: usize, bytes: &[u8]) {
        let _gone = self.clients[client].write_all(bytes);
    }

    fn answer(&mut self, request: &Request) -> Vec<u8> {
        const SET_SELECTION_OWNER: u8 = 22;
        const GET_SELECTION_OWNER: u8 = 23;
        const GET_INPUT_FOCUS: u8 = 43;
        match request.opcode {
            INTERN_ATOM => intern(request, &mut self.atoms),
            SET_SELECTION_OWNER => {
                let (owner, selection) = (request.word(0), request.word(1));
                let replaced = if owner == proto::NONE {
                    self.owners.remove(&selection)
                } else {
                    self.owners.insert(selection, owner)
                };
                if let Some(replaced) = replaced.filter(|&replaced| replaced != owner) {
                    self.clear(replaced, selection);
                }
                Vec::new()
            }
            GET_SELECTION_OWNER => {
                let owner = self.owners.get(&request.word(0)).copied();
                let owner = owner.unwrap_or(proto::NONE).to_le_bytes();
                reply(request.sequence, 0, &owner, &[])
            }
            GET_INPUT_FOCUS => reply(request.sequence, 0, &[], &[]),
            _ => Vec::new(),
        }
    }

    /// `SelectionClear` to the client of `window`.
    fn clear(&mut self, window: u32, selection: u32) {
        let client = usize::try_from(window / CLIENT_IDS).unwrap() - 1;
        let mut event = vec![29, 0, 0, 0];
        for word in [proto::CURRENT_TIME, window, selection] {
            event.extend_from_slice(&word.to_le_bytes());
        }
        event.resize(32, 0);
        self.send(client, &event);
    }
}

/// The setup a server accepts client `client` with: one screen, with [`ROOT`] as its root.
fn accepted_setup(client: usize) -> Vec<u8> {
    let base = CLIENT_IDS * (u32::try_from(client).unwrap() + 1);
    let mut body = Writer::default();
    body.u32(0).u32(base).u32(CLIENT_IDS / 2 - 1).u32(0);
    body.u16(0)
        .u16(0xffff)
        .u8(1)
        .u8(0)
        .zeros(4)
        .u8(8)
        .u8(255)
        .zeros(4);
    body.u32(ROOT).zeros(35).u8(0);
    let body = body.into_bytes();
    let mut setup = Writer::default();
    setup.u8(1).zeros(1).u16(11).u16(0);
    setup
        .u16(u16::try_from(body.len() / 4).unwrap())
        .bytes(&body);
    setup.into_bytes()
}

fn next_request(stream: &mut BufReader<UnixStream>, sequence: &mut u16) -> Option<Request> {
    let (opcode, data, body) = read_request(stream)?;
    *sequence = sequence.wrapping_add(1);
    Some(Request {
        opcode,
        data,
        body,
        sequence: *sequence,
        last_sent: !more_sent(stream),
    })
}

fn intern(request: &Request, atoms: &mut Atoms) -> Vec<u8> {
    let length = usize::from(u16::from_le_bytes([request.body[0], request.body[1]]));
    let name = String::from_utf8(request.body[4..4 + length].to_vec()).unwrap();
    reply(request.sequence, 0, &atoms.get(&name).to_le_bytes(), &[])
}

fn read_request(stream: &mut BufReader<UnixStream>) -> Option<(u8, u8, Vec<u8>)> {
    let mut head = [0; 4];
    stream.read_exact(&mut head).ok()?;
    let words = usize::from(u16::from_le_bytes([head[2], head[3]]));
    let mut body = vec![0; words * 4 - 4];
    stream.read_exact(&mut body).ok()?;
    Some((head[0], head[1], body))
}

/// Whether the client has sent bytes past what the server read, without waiting for any.
fn more_sent(stream: &mut BufReader<UnixStream>) -> bool {
    if !stream.buffer().is_empty() {
        return true;
    }
    stream.get_ref().set_nonblocking(true).unwrap();
    let sent = matches!(stream.fill_buf(), Ok(bytes) if !bytes.is_empty());
    stream.get_ref().set_nonblocking(false).unwrap();
    sent
}

pub(crate) struct Request {
    pub(crate) opcode: u8,
    /// The second byte: an extension's minor opcode.
    pub(crate) data: u8,
    pub(crate) body: Vec<u8>,
    pub(crate) sequence: u16,
    /// The client had sent nothing after this request when the server read it. A client that
    /// ended there, killed by a signal, would leave the server as this request leaves it.
    pub(crate) last_sent: bool,
}

impl Request {
    /// The body's `index`-th 32-bit word.
    pub(crate) fn word(&self, index: usize) -> u32 {
        u32::from_le_bytes(self.body[index * 4..index * 4 + 4].try_into().unwrap())
    }
}

/// Atoms by name, numbered on first use. The predefined ones keep their numbers.
#[derive(Default)]
pub(crate) struct Atoms(HashMap<String, u32>);

impl Atoms {
    pub(crate) fn get(&mut self, name: &str) -> u32 {
        match name {
            "ATOM" => proto::ATOM,
            "WM_CLASS" => proto::WM_CLASS,
            "WM_NAME" => proto::WM_NAME,
            _ => {
                let next = 1000 + u32::try_from(self.0.len()).unwrap();
                *self.0.entry(name.to_owned()).or_insert(next)
            }
        }
    }

    /// The reply to `GetAtomName`.
    pub(crate) fn name_reply(&self, sequence: u16, atom: u32) -> Vec<u8> {
        let name = self
            .0
            .iter()
            .find(|&(_, &known)| known == atom)
            .map(|(name, _)| name.as_bytes())
            .unwrap();
        let length = u16::try_from(name.len()).unwrap().to_le_bytes();
        let mut extra = name.to_vec();
        extra.resize(name.len().div_ceil(4) * 4, 0);
        reply(sequence, 0, &length, &extra)
    }
}

/// A reply: `fields` fill the rest of the 32-byte head, `extra` follows it.
pub(crate) fn reply(sequence: u16, detail: u8, fields: &[u8], extra: &[u8]) -> Vec<u8> {
    let mut out = vec![1, detail];
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&u32::try_from(extra.len() / 4).unwrap().to_le_bytes());
    out.extend_from_slice(fields);
    out.resize(32, 0);
    out.extend_from_slice(extra);
    out
}

/// The reply to `GetProperty`.
pub(crate) fn property(sequence: u16, kind: u32, format: u8, value: &[u8]) -> Vec<u8> {
    let items = value.len() / usize::from(format / 8);
    let mut fields = kind.to_le_bytes().to_vec();
    fields.extend_from_slice(&0_u32.to_le_bytes());
    fields.extend_from_slice(&u32::try_from(items).unwrap().to_le_bytes());
    let mut extra = value.to_vec();
    extra.resize(value.len().div_ceil(4) * 4, 0);
    reply(sequence, format, &fields, &extra)
}

pub(crate) fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

pub(crate) const BAD_WINDOW: u8 = 3;

pub(crate) fn error(sequence: u16, code: u8, value: u32, major: u8) -> Vec<u8> {
    let mut out = vec![0, code];
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&value.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.push(major);
    out.resize(32, 0);
    out
}

/// The answer to `ConvertSelection`.
pub(crate) fn selection_notify(
    requestor: u32,
    selection: u32,
    target: u32,
    property: u32,
) -> Vec<u8> {
    let mut out = vec![31, 0, 0, 0];
    for word in [0, requestor, selection, target, property] {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out.resize(32, 0);
    out
}
