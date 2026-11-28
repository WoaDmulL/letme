//! The ei wire format: a 64-bit object id, the message length and the opcode, then the arguments,
//! each 4 bytes or padded to a multiple of 4, in the native byte order. File descriptors travel
//! beside the bytes, in the order the messages list them.

use crate::proto::{Reader, Writer};

pub(crate) const HEADER: usize = 16;
/// libei drops a peer whose message is longer.
pub(crate) const MAX_MESSAGE: usize = 1 << 20;

#[derive(Debug, Default)]
pub(crate) struct Args {
    writer: Writer,
    /// A string held a NUL, where the reader would end it.
    has_nul: bool,
}

impl Args {
    pub(crate) fn uint(&mut self, value: u32) -> &mut Self {
        self.writer.u32_ne(value);
        self
    }

    pub(crate) fn int(&mut self, value: i32) -> &mut Self {
        self.writer.i32_ne(value);
        self
    }

    pub(crate) fn uint64(&mut self, value: u64) -> &mut Self {
        self.writer.u64_ne(value);
        self
    }

    pub(crate) fn float(&mut self, value: f32) -> &mut Self {
        self.writer.f32_ne(value);
        self
    }

    /// An object id, a `new_id` or an `object` argument.
    pub(crate) fn object(&mut self, id: u64) -> &mut Self {
        self.uint64(id)
    }

    pub(crate) fn string(&mut self, text: &str) -> &mut Self {
        self.has_nul |= text.contains('\0');
        let length = text.len().saturating_add(1);
        self.uint(u32::try_from(length).unwrap_or(u32::MAX));
        self.writer.bytes(text.as_bytes()).u8(0).pad();
        self
    }
}

/// A request to `object` with the arguments `build` writes. `None` when it is too long or a
/// string holds a NUL.
pub(crate) fn request(object: u64, opcode: u32, build: impl FnOnce(&mut Args)) -> Option<Vec<u8>> {
    let mut args = Args::default();
    build(&mut args);
    if args.has_nul {
        return None;
    }
    let body = args.writer.as_bytes();
    let length = body
        .len()
        .checked_add(HEADER)
        .filter(|&length| length <= MAX_MESSAGE)?;
    let mut writer = Writer::default();
    writer
        .u64_ne(object)
        .u32_ne(u32::try_from(length).ok()?)
        .u32_ne(opcode)
        .bytes(body);
    Some(writer.into_bytes())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) object: u64,
    pub(crate) opcode: u32,
    /// Counts the header.
    pub(crate) length: usize,
}

/// `None` when `bytes` is shorter than a header, or the header names an impossible length.
pub(crate) fn read_header(bytes: &[u8]) -> Option<Header> {
    let mut reader = Reader::new(bytes);
    let object = reader.u64_ne()?;
    let length = usize::try_from(reader.u32_ne()?).ok()?;
    let opcode = reader.u32_ne()?;
    let possible = (HEADER..=MAX_MESSAGE).contains(&length) && length % 4 == 0;
    possible.then_some(Header {
        object,
        opcode,
        length,
    })
}

/// The opcode of `message` and its arguments; `None` when the message is shorter than its header
/// says.
pub(crate) fn read_message(message: &[u8]) -> Option<(u32, ArgReader<'_>)> {
    let header = read_header(message)?;
    let body = message.get(HEADER..header.length)?;
    Some((
        header.opcode,
        ArgReader {
            reader: Reader::new(body),
        },
    ))
}

/// Every read past the end returns `None`.
#[derive(Debug, Clone)]
pub(crate) struct ArgReader<'a> {
    reader: Reader<'a>,
}

impl ArgReader<'_> {
    pub(crate) fn uint(&mut self) -> Option<u32> {
        self.reader.u32_ne()
    }

    #[cfg(test)]
    pub(crate) fn int(&mut self) -> Option<i32> {
        self.reader.i32_ne()
    }

    pub(crate) fn uint64(&mut self) -> Option<u64> {
        self.reader.u64_ne()
    }

    #[cfg(test)]
    pub(crate) fn float(&mut self) -> Option<f32> {
        self.reader.f32_ne()
    }

    pub(crate) fn object(&mut self) -> Option<u64> {
        self.uint64()
    }

    /// A null string reads as empty. Invalid UTF-8 becomes U+FFFD.
    pub(crate) fn string(&mut self) -> Option<String> {
        let length = usize::try_from(self.uint()?).ok()?;
        let bytes = self.reader.bytes(length)?;
        self.reader.skip_padding(length)?;
        let text = match bytes.split_last() {
            Some((0, text)) => text,
            Some(_) => return None,
            None => &[],
        };
        Some(String::from_utf8_lossy(text).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_ne_bytes()).collect()
    }

    #[test]
    fn a_message_is_its_64_bit_object_then_its_length_then_its_opcode() {
        let bytes = request(0x0000_0002_0000_0001, 3, |args| {
            args.uint(7);
        })
        .unwrap();
        let mut expected = 0x0000_0002_0000_0001_u64.to_ne_bytes().to_vec();
        expected.extend(words(&[20, 3, 7]));
        assert_eq!(bytes, expected);
    }

    #[test]
    fn a_string_counts_its_terminator_and_pads_to_four() {
        let bytes = request(1, 0, |args| {
            args.string("hello");
        })
        .unwrap();
        let body = &bytes[HEADER..];
        assert_eq!(body, b"\x06\0\0\0hello\0\0\0");
    }

    #[test]
    fn an_empty_string_is_its_length_and_four_zeros() {
        let bytes = request(1, 0, |args| {
            args.string("");
        })
        .unwrap();
        assert_eq!(&bytes[HEADER..], [1, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn arguments_read_back_in_order() {
        let bytes = request(9, 2, |args| {
            args.uint(7)
                .int(-3)
                .uint64(u64::MAX - 1)
                .float(-2.5)
                .string("seat")
                .object(0xff00_0000_0000_0001);
        })
        .unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(opcode, 2);
        assert_eq!(args.uint(), Some(7));
        assert_eq!(args.int(), Some(-3));
        assert_eq!(args.uint64(), Some(u64::MAX - 1));
        assert_eq!(args.float(), Some(-2.5));
        assert_eq!(args.string().as_deref(), Some("seat"));
        assert_eq!(args.object(), Some(0xff00_0000_0000_0001));
        assert_eq!(args.uint(), None);
    }

    #[test]
    fn a_null_string_reads_as_empty() {
        let bytes = request(1, 0, |args| {
            args.uint(0);
        })
        .unwrap();
        assert_eq!(
            read_message(&bytes).unwrap().1.string().as_deref(),
            Some("")
        );
    }

    #[test]
    fn a_string_with_a_nul_is_refused() {
        let bytes = request(1, 0, |args| {
            args.string("a\0b");
        });
        assert_eq!(bytes, None);
    }

    #[test]
    fn a_header_with_an_impossible_length_is_unreadable() {
        let header = |length: u32| {
            let mut bytes = 1_u64.to_ne_bytes().to_vec();
            bytes.extend(words(&[length, 0]));
            read_header(&bytes)
        };
        assert_eq!(header(12), None);
        assert_eq!(header(18), None);
        assert_eq!(header(u32::try_from(MAX_MESSAGE).unwrap() + 4), None);
        assert_eq!(header(16).map(|header| header.length), Some(16));
        assert_eq!(read_header(&[0; 15]), None);
    }

    #[test]
    fn a_message_shorter_than_its_header_says_is_unreadable() {
        let mut bytes = request(1, 0, |args| {
            args.uint(1);
        })
        .unwrap();
        bytes.pop();
        assert!(read_message(&bytes).is_none());
    }

    #[test]
    fn a_string_without_its_terminator_is_unreadable() {
        let bytes = request(1, 0, |args| {
            args.uint(4).uint(u32::from_ne_bytes(*b"seat"));
        })
        .unwrap();
        assert_eq!(read_message(&bytes).unwrap().1.string(), None);
    }
}
