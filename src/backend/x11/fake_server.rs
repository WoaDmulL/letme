//! A scripted X server on the other end of a socket pair, for what Xvfb never does on cue: an
//! error for one request, a window that closes mid-search, a late answer, half a packet.
#![expect(
    clippy::arithmetic_side_effects,
    reason = "test code: a length that overflows fails the test, as it should"
)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::thread;

use super::Connection;
use crate::proto::x11::{self as proto, Setup};

pub(crate) const ROOT: u32 = 0x100;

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
    const INTERN_ATOM: u8 = 16;
    let (connection, mut stream) = pair();
    thread::spawn(move || {
        let mut atoms = Atoms::default();
        let mut sequence: u16 = 0;
        while let Some((opcode, body)) = read_request(&mut stream) {
            sequence = sequence.wrapping_add(1);
            let request = Request {
                opcode,
                body,
                sequence,
            };
            let out = if opcode == INTERN_ATOM {
                let length = usize::from(u16::from_le_bytes([request.body[0], request.body[1]]));
                let name = String::from_utf8(request.body[4..4 + length].to_vec()).unwrap();
                reply(sequence, 0, &atoms.get(&name).to_le_bytes(), &[])
            } else {
                answer(&request, &mut atoms)
            };
            if stream.write_all(&out).is_err() {
                return;
            }
        }
    });
    connection
}

fn read_request(stream: &mut UnixStream) -> Option<(u8, Vec<u8>)> {
    let mut head = [0; 4];
    stream.read_exact(&mut head).ok()?;
    let words = usize::from(u16::from_le_bytes([head[2], head[3]]));
    let mut body = vec![0; words * 4 - 4];
    stream.read_exact(&mut body).ok()?;
    Some((head[0], body))
}

pub(crate) struct Request {
    pub(crate) opcode: u8,
    pub(crate) body: Vec<u8>,
    pub(crate) sequence: u16,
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
