//! The Wayland wire format. File descriptors travel beside the bytes, in the order the messages
//! list them.

use crate::proto::{Reader, Writer};

pub(crate) const HEADER: usize = 8;
/// libwayland drops a client that sends a longer message.
const MAX_MESSAGE: usize = 4096;

/// The arguments of a message, in order.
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

    /// A fixed-point number given in whole units: 24 bits of integer, 8 of fraction.
    pub(crate) fn fixed(&mut self, value: i32) -> &mut Self {
        self.int(value.saturating_mul(256))
    }

    /// 0 is no object.
    pub(crate) fn object(&mut self, id: u32) -> &mut Self {
        self.uint(id)
    }

    pub(crate) fn string(&mut self, text: &str) -> &mut Self {
        self.has_nul |= text.contains('\0');
        let length = text.len().saturating_add(1);
        self.uint(u32::try_from(length).unwrap_or(u32::MAX));
        self.writer.bytes(text.as_bytes()).u8(0).pad();
        self
    }

    #[cfg(test)]
    pub(crate) fn array(&mut self, bytes: &[u8]) -> &mut Self {
        self.uint(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
        self.writer.bytes(bytes).pad();
        self
    }
}

/// A request to `object` with the arguments `build` writes. `None` when it is too long or a
/// string holds a NUL.
pub(crate) fn request(object: u32, opcode: u16, build: impl FnOnce(&mut Args)) -> Option<Vec<u8>> {
    let mut args = Args::default();
    build(&mut args);
    message(object, opcode, &args)
}

fn message(object: u32, opcode: u16, args: &Args) -> Option<Vec<u8>> {
    if args.has_nul {
        return None;
    }
    let body = args.writer.as_bytes();
    let size = body
        .len()
        .checked_add(HEADER)
        .filter(|&size| size <= MAX_MESSAGE)?;
    let size = u16::try_from(size).ok()?;
    let mut writer = Writer::default();
    writer
        .u32_ne(object)
        .u32_ne((u32::from(size) << 16) | u32::from(opcode))
        .bytes(body);
    Some(writer.into_bytes())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) object: u32,
    pub(crate) opcode: u16,
    /// Counts the header.
    pub(crate) size: usize,
}

/// `None` when `bytes` is shorter than a header, or the header names an impossible size.
pub(crate) fn read_header(bytes: &[u8]) -> Option<Header> {
    let mut reader = Reader::new(bytes);
    let object = reader.u32_ne()?;
    let size_and_opcode = reader.u32_ne()?;
    let opcode = u16::try_from(size_and_opcode & 0xffff).ok()?;
    let size = usize::try_from(size_and_opcode >> 16).ok()?;
    (size >= HEADER && size % 4 == 0).then_some(Header {
        object,
        opcode,
        size,
    })
}

/// The opcode of `message` and its arguments; `None` when the message is shorter than its header
/// says.
pub(crate) fn read_message(message: &[u8]) -> Option<(u16, ArgReader<'_>)> {
    let header = read_header(message)?;
    let body = message.get(HEADER..header.size)?;
    let reader = Reader::new(body);
    Some((header.opcode, ArgReader { reader }))
}

/// Every read past the end returns `None`.
#[derive(Debug, Clone)]
pub(crate) struct ArgReader<'a> {
    reader: Reader<'a>,
}

impl<'a> ArgReader<'a> {
    pub(crate) fn uint(&mut self) -> Option<u32> {
        self.reader.u32_ne()
    }

    pub(crate) fn int(&mut self) -> Option<i32> {
        self.reader.i32_ne()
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

    pub(crate) fn array(&mut self) -> Option<&'a [u8]> {
        let length = usize::try_from(self.uint()?).ok()?;
        let bytes = self.reader.bytes(length)?;
        self.reader.skip_padding(length)?;
        Some(bytes)
    }
}

/// The 32-bit values of an `array` argument.
pub(crate) fn words(array: &[u8]) -> impl Iterator<Item = u32> + '_ {
    let mut reader = Reader::new(array);
    std::iter::from_fn(move || reader.u32_ne())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words_to_bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_ne_bytes()).collect()
    }

    #[test]
    fn a_message_is_its_object_then_its_size_and_opcode_then_its_arguments() {
        let bytes = request(3, 1, |args| {
            args.uint(7);
        })
        .unwrap();
        assert_eq!(bytes, words_to_bytes(&[3, (12 << 16) | 1, 7]));
    }

    #[test]
    fn a_string_counts_its_terminator_and_pads_to_four() {
        let bytes = request(1, 0, |args| {
            args.string("seat");
        })
        .unwrap();
        let mut expected = words_to_bytes(&[1, 20 << 16, 5]);
        expected.extend_from_slice(b"seat\0\0\0\0");
        assert_eq!(bytes, expected);
    }

    #[test]
    fn arguments_read_back_in_order() {
        let bytes = request(1, 2, |args| {
            args.uint(7).int(-3).string("seat").fixed(-2);
        })
        .unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(opcode, 2);
        assert_eq!(args.uint(), Some(7));
        assert_eq!(args.int(), Some(-3));
        assert_eq!(args.string().as_deref(), Some("seat"));
        assert_eq!(args.int(), Some(-512));
        assert_eq!(args.uint(), None);
    }

    #[test]
    fn an_array_reads_back_and_splits_into_words() {
        let bytes = request(1, 0, |args| {
            args.array(&words_to_bytes(&[2, 3]));
        })
        .unwrap();
        let array = read_message(&bytes).unwrap().1.array().unwrap();
        assert_eq!(words(array).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn a_message_longer_than_libwayland_takes_is_refused() {
        let fits = request(1, 0, |args| {
            args.array(&[0; MAX_MESSAGE - HEADER - 4]);
        });
        assert_eq!(fits.map(|bytes| bytes.len()), Some(MAX_MESSAGE));
        let too_long = request(1, 0, |args| {
            args.array(&[0; MAX_MESSAGE - HEADER]);
        });
        assert_eq!(too_long, None);
    }

    #[test]
    fn a_string_with_a_nul_is_refused() {
        let bytes = request(1, 0, |args| {
            args.string("text/plain\0image/png");
        });
        assert_eq!(bytes, None);
    }

    #[test]
    fn a_header_with_an_impossible_size_is_unreadable() {
        assert_eq!(read_header(&words_to_bytes(&[1, 5 << 16])), None);
        assert_eq!(read_header(&words_to_bytes(&[1, 10 << 16])), None);
        assert_eq!(read_header(&words_to_bytes(&[1])), None);
    }

    #[test]
    fn a_message_shorter_than_its_header_says_is_unreadable() {
        assert!(read_message(&words_to_bytes(&[1, 12 << 16])).is_none());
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
