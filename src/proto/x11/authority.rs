//! `~/.Xauthority`: entries of a big-endian family and four length-prefixed strings.

use crate::proto::Reader;

const FAMILY_LOCAL: u16 = 256;
const FAMILY_WILD: u16 = 65535;
const MIT_MAGIC_COOKIE: &[u8] = b"MIT-MAGIC-COOKIE-1";

struct Entry<'a> {
    family: u16,
    address: &'a [u8],
    number: &'a [u8],
    name: &'a [u8],
    data: &'a [u8],
}

/// The cookie for a local display. An entry for this host wins over one for any host, as in
/// libxcb.
pub(crate) fn find_cookie(file: &[u8], display: u32, hostname: &[u8]) -> Option<Vec<u8>> {
    let number = display.to_string();
    let mut fallback = None;
    let mut reader = Reader::new(file);
    while let Some(entry) = read_entry(&mut reader) {
        let local = entry.family == FAMILY_LOCAL || entry.family == FAMILY_WILD;
        let matches = entry.number.is_empty() || entry.number == number.as_bytes();
        if !local || !matches || entry.name != MIT_MAGIC_COOKIE {
            continue;
        }
        if entry.address == hostname {
            return Some(entry.data.to_vec());
        }
        fallback.get_or_insert_with(|| entry.data.to_vec());
    }
    fallback
}

fn read_entry<'a>(reader: &mut Reader<'a>) -> Option<Entry<'a>> {
    let family = reader.u16_be()?;
    let mut string = || {
        let length = reader.u16_be()?;
        reader.bytes(usize::from(length))
    };
    Some(Entry {
        family,
        address: string()?,
        number: string()?,
        name: string()?,
        data: string()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(family: u16, address: &[u8], number: &[u8], data: &[u8]) -> Vec<u8> {
        let mut bytes = family.to_be_bytes().to_vec();
        for field in [address, number, MIT_MAGIC_COOKIE, data] {
            bytes.extend_from_slice(&u16::try_from(field.len()).unwrap().to_be_bytes());
            bytes.extend_from_slice(field);
        }
        bytes
    }

    #[test]
    fn the_entry_for_this_host_and_display_wins() {
        let file = [
            entry(FAMILY_LOCAL, b"other", b"1", b"wrong-host"),
            entry(FAMILY_LOCAL, b"here", b"0", b"wrong-display"),
            entry(FAMILY_LOCAL, b"here", b"1", b"right"),
        ]
        .concat();
        assert_eq!(find_cookie(&file, 1, b"here"), Some(b"right".to_vec()));
    }

    #[test]
    fn another_host_is_the_fallback() {
        let file = entry(FAMILY_LOCAL, b"container", b"1", b"cookie");
        assert_eq!(find_cookie(&file, 1, b"here"), Some(b"cookie".to_vec()));
        assert_eq!(find_cookie(&file, 2, b"here"), None);
    }

    #[test]
    fn a_truncated_file_ends_the_search() {
        let file = entry(FAMILY_LOCAL, b"here", b"1", b"cookie");
        assert_eq!(find_cookie(&file[..file.len() - 1], 1, b"here"), None);
    }
}
