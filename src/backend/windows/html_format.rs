//! `HTML Format` (`CF_HTML`), the format Windows apps exchange HTML in: a header of byte offsets,
//! then an HTML document that holds the fragment between `<!--StartFragment-->` and
//! `<!--EndFragment-->`. The offsets come from another process, so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

use std::ops::Range;
use std::str;

const START_MARKER: &[u8] = b"<!--StartFragment-->";
const END_MARKER: &[u8] = b"<!--EndFragment-->";
/// Microsoft's document around a fragment, with the line ends Chromium writes.
const BEFORE_FRAGMENT: &[u8] = b"<html>\r\n<body>\r\n<!--StartFragment-->";
const AFTER_FRAGMENT: &[u8] = b"<!--EndFragment-->\r\n</body>\r\n</html>";
const OFFSET_NAMES: [&str; 4] = ["StartHTML", "EndHTML", "StartFragment", "EndFragment"];
/// Every offset gets this many digits, zero padded, so the header's length does not depend on them.
const OFFSET_DIGITS: usize = 10;
/// `StartHTML` and `EndHTML` when the data holds only the fragment.
const NO_DOCUMENT: &[u8] = b"-1";

/// The header, then the document, then a NUL, as Chromium and Firefox write it. HTML that marks
/// its fragment with both comments is the document. Other HTML is the fragment, and goes into a
/// document of its own. `None` when an offset needs more than 10 digits.
pub(crate) fn encode(html: &[u8]) -> Option<Vec<u8>> {
    let (document, fragment) = match marked_fragment(html) {
        Some(fragment) => (html.to_vec(), fragment),
        None => wrapped(html)?,
    };
    let length = header([0; 4])?.len();
    let offsets = [
        length,
        length.checked_add(document.len())?,
        length.checked_add(fragment.start)?,
        length.checked_add(fragment.end)?,
    ];
    let mut data = header(offsets)?;
    data.extend_from_slice(&document);
    data.push(0);
    Some(data)
}

/// The document, from `StartHTML` to `EndHTML`, markers included, as Chromium, Firefox and Qt give
/// `text/html` to apps. The fragment when the header gives `-1` for both. `None` when the data does
/// not start with a header whose offsets fit it.
pub(crate) fn decode(data: &[u8]) -> Option<&[u8]> {
    let header = Header::read(data)?;
    data.get(header.document.unwrap_or(header.fragment))
}

/// After the first start marker, up to the last end marker, as Chromium finds the fragment.
fn marked_fragment(html: &[u8]) -> Option<Range<usize>> {
    let start = find(html, START_MARKER)?.checked_add(START_MARKER.len())?;
    let end = rfind(html, END_MARKER)?;
    (start <= end).then_some(start..end)
}

fn find(bytes: &[u8], part: &[u8]) -> Option<usize> {
    bytes.windows(part.len()).position(|window| window == part)
}

fn rfind(bytes: &[u8], part: &[u8]) -> Option<usize> {
    bytes.windows(part.len()).rposition(|window| window == part)
}

fn wrapped(fragment: &[u8]) -> Option<(Vec<u8>, Range<usize>)> {
    let start = BEFORE_FRAGMENT.len();
    let end = start.checked_add(fragment.len())?;
    Some((
        [BEFORE_FRAGMENT, fragment, AFTER_FRAGMENT].concat(),
        start..end,
    ))
}

/// The offsets in the order of [`OFFSET_NAMES`].
fn header(offsets: [usize; 4]) -> Option<Vec<u8>> {
    let mut header = b"Version:0.9\r\n".to_vec();
    for (name, offset) in OFFSET_NAMES.into_iter().zip(offsets) {
        let digits = format!("{offset:0OFFSET_DIGITS$}");
        if digits.len() > OFFSET_DIGITS {
            return None;
        }
        header.extend_from_slice(format!("{name}:{digits}\r\n").as_bytes());
    }
    Some(header)
}

/// Where the parts are in the data, each after the header and within the data, and the fragment
/// within the document.
#[derive(Debug, PartialEq, Eq)]
struct Header {
    document: Option<Range<usize>>,
    fragment: Range<usize>,
}

impl Header {
    fn read(data: &[u8]) -> Option<Self> {
        let fields = Fields::read(data)?;
        let fragment = fields.range("StartFragment", "EndFragment")?;
        let no_document =
            fields.value("StartHTML")? == NO_DOCUMENT && fields.value("EndHTML")? == NO_DOCUMENT;
        if no_document {
            return Some(Self {
                document: None,
                fragment,
            });
        }
        let document = fields.range("StartHTML", "EndHTML")?;
        let holds_fragment = document.start <= fragment.start && fragment.end <= document.end;
        holds_fragment.then_some(Self {
            document: Some(document),
            fragment,
        })
    }
}

/// The `name:value` lines that start the data, `Version` first. A line ends with CR, LF or CR LF,
/// and the first line of another form starts the HTML.
struct Fields<'a> {
    lines: Vec<(&'a [u8], &'a [u8])>,
    length: usize,
    data_length: usize,
}

impl<'a> Fields<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        let mut lines = Vec::new();
        let mut rest = data;
        while let Some((line, after)) = split_line(rest) {
            let Some(field) = field(line) else {
                break;
            };
            lines.push(field);
            rest = after;
        }
        let (first, _) = lines.first()?;
        if *first != b"Version" {
            return None;
        }
        Some(Self {
            lines,
            length: data.len().checked_sub(rest.len())?,
            data_length: data.len(),
        })
    }

    fn value(&self, name: &str) -> Option<&'a [u8]> {
        let (_, value) = self
            .lines
            .iter()
            .find(|(known, _)| *known == name.as_bytes())?;
        Some(value)
    }

    fn range(&self, start: &str, end: &str) -> Option<Range<usize>> {
        let range = offset(self.value(start)?)?..offset(self.value(end)?)?;
        let fits = self.length <= range.start && range.start <= range.end;
        (fits && range.end <= self.data_length).then_some(range)
    }
}

/// A line and the bytes after its line end. `None` when no line end follows.
fn split_line(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes
        .iter()
        .position(|&byte| byte == b'\r' || byte == b'\n')?;
    let (line, rest) = bytes.split_at_checked(end)?;
    let rest = rest.strip_prefix(b"\r\n").or_else(|| rest.get(1..))?;
    Some((line, rest))
}

/// The value without the blanks around it. A name is ASCII letters and digits.
fn field(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let colon = line.iter().position(|&byte| byte == b':')?;
    let (name, value) = line.split_at_checked(colon)?;
    let is_name = !name.is_empty() && name.iter().all(u8::is_ascii_alphanumeric);
    is_name.then_some((name, value.get(1..)?.trim_ascii()))
}

fn offset(value: &[u8]) -> Option<usize> {
    str::from_utf8(value).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAGMENT: &[u8] = b"<b>x</b>";
    const ENCODED: &[u8] = b"Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000185\r\n\
        StartFragment:0000000141\r\nEndFragment:0000000149\r\n\
        <html>\r\n<body>\r\n<!--StartFragment--><b>x</b><!--EndFragment-->\r\n</body>\r\n</html>\0";
    const DOCUMENT: &[u8] =
        b"<html>\r\n<body>\r\n<!--StartFragment--><b>x</b><!--EndFragment-->\r\n</body>\r\n</html>";

    #[test]
    fn a_fragment_goes_into_a_document_after_the_header_and_comes_back_in_it() {
        let encoded = encode(FRAGMENT).unwrap();
        assert_eq!(encoded, ENCODED);
        let decoded = decode(&encoded).unwrap();
        assert_eq!(decoded, DOCUMENT);
        assert_eq!(encode(decoded).unwrap(), ENCODED);
    }

    #[test]
    fn offsets_count_the_bytes_of_utf8_not_its_characters() {
        let fragment = "é🎉".as_bytes();
        let encoded = encode(fragment).unwrap();
        let header = Header::read(&encoded).unwrap();
        assert_eq!(header.document, Some(105..183));
        assert_eq!(header.fragment, 141..147);
        assert_eq!(&encoded[141..147], fragment);
        let document = [BEFORE_FRAGMENT, fragment, AFTER_FRAGMENT].concat();
        assert_eq!(decode(&encoded).unwrap(), document);
    }

    #[test]
    fn html_that_marks_its_fragment_is_kept_whole_as_the_document() {
        let document: &[u8] = b"<html><body><table><!--StartFragment--><tr><td>1</td></tr>\
            <!--EndFragment--></table></body></html>";
        let encoded = encode(document).unwrap();
        assert_eq!(decode(&encoded).unwrap(), document);
        let header = Header::read(&encoded).unwrap();
        assert_eq!(&encoded[header.fragment], b"<tr><td>1</td></tr>");
    }

    #[test]
    fn html_without_both_markers_in_order_is_a_fragment() {
        let reversed: &[u8] = b"<!--EndFragment-->x<!--StartFragment-->";
        let start_only: &[u8] = b"<!--StartFragment-->x";
        for html in [reversed, start_only] {
            let encoded = encode(html).unwrap();
            let header = Header::read(&encoded).unwrap();
            assert_eq!(&encoded[header.fragment], html);
            let document = [BEFORE_FRAGMENT, html, AFTER_FRAGMENT].concat();
            assert_eq!(decode(&encoded).unwrap(), document);
        }
    }

    #[test]
    fn the_document_is_read_with_or_without_a_source_url() {
        let firefox: &[u8] = b"Version:0.9\r\nStartHTML:00000097\r\nEndHTML:00000175\r\n\
            StartFragment:00000131\r\nEndFragment:00000139\r\n\
            <html><body>\r\n<!--StartFragment--><b>x</b><!--EndFragment-->\r\n</body>\r\n</html>\0";
        let with_source: &[u8] = b"Version:0.9\r\nStartHTML:00000129\r\nEndHTML:00000207\r\n\
            StartFragment:00000163\r\nEndFragment:00000171\r\nSourceURL:https://example.org/\r\n\
            <html><body>\r\n<!--StartFragment--><b>x</b><!--EndFragment-->\r\n</body>\r\n</html>\0";
        let document: &[u8] =
            b"<html><body>\r\n<!--StartFragment--><b>x</b><!--EndFragment-->\r\n</body>\r\n</html>";
        assert_eq!(decode(firefox), Some(document));
        assert_eq!(decode(with_source), Some(document));
    }

    #[test]
    fn a_header_with_lf_line_ends_is_read_as_wine_writes_it() {
        let wine = "Version:0.9\nStartHTML:0000000100\nEndHTML:0000000152\n\
            StartFragment:0000000120\nEndFragment:0000000134\n\
            <!--StartFragment--><b>héllo</b>\n<!--EndFragment-->\0";
        let document = "<!--StartFragment--><b>héllo</b>\n<!--EndFragment-->";
        assert_eq!(decode(wine.as_bytes()), Some(document.as_bytes()));
    }

    #[test]
    fn without_a_document_the_fragment_is_read() {
        let fragment_only: &[u8] = b"Version:1.0\nStartHTML:-1\nEndHTML:-1\n\
            StartFragment:88\nEndFragment:96\n<!--StartFragment--><b>x</b><!--EndFragment-->";
        assert_eq!(decode(fragment_only), Some(FRAGMENT));
    }

    #[test]
    fn a_malformed_header_reads_as_none() {
        let valid = str::from_utf8(ENCODED).unwrap();
        let malformed = [
            String::new(),
            "<b>x</b>".to_owned(),
            valid.replace("Version:0.9\r\n", ""),
            valid.replace("EndFragment:0000000149\r\n", ""),
            valid.replace("StartHTML:0000000105", "StartHTML:0000000x05"),
            valid.replace("StartHTML:0000000105", "StartHTML:99999999999999999999999"),
            valid.replace("StartHTML:0000000105", "StartHTML:0000000000"),
            valid.replace("StartHTML:0000000105", "StartHTML:-1"),
            valid.replace("EndHTML:0000000185", "EndHTML:0000000999"),
            valid.replace("EndHTML:0000000185", "EndHTML:0000000145"),
            valid.replace("EndFragment:0000000149", "EndFragment:0000000140"),
        ];
        for data in malformed {
            assert_eq!(decode(data.as_bytes()), None, "{data:?}");
        }
    }

    #[test]
    fn data_cut_short_reads_as_none_until_the_document_is_whole() {
        for length in 0..ENCODED.len() {
            let expected = (length >= 185).then_some(DOCUMENT);
            assert_eq!(decode(&ENCODED[..length]), expected, "{length}");
        }
    }

    #[test]
    fn an_offset_of_more_than_ten_digits_is_refused() {
        assert_eq!(header([usize::MAX, 0, 0, 0]), None);
    }
}
