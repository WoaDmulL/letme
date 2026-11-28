//! What the server sends after the setup: replies, errors and events. Each starts with 32
//! bytes; a reply says how many more follow.

use crate::proto::Reader;

pub(crate) const HEAD: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packet {
    /// The caller keeps the bytes: reply readers take the whole reply, head included.
    Reply {
        sequence: u16,
    },
    Error(XError),
    Event(Event),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct XError {
    pub(crate) code: u8,
    pub(crate) sequence: u16,
    pub(crate) value: u32,
    pub(crate) major: u8,
    pub(crate) minor: u16,
}

/// An app asks the selection's owner to write `target` into `property` on `requestor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SelectionRequest {
    pub(crate) time: u32,
    pub(crate) requestor: u32,
    pub(crate) selection: u32,
    pub(crate) target: u32,
    pub(crate) property: u32,
}

/// The events `letme` acts on. The rest are `Other`, so they can be skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    SelectionRequest(SelectionRequest),
    SelectionNotify {
        requestor: u32,
        selection: u32,
        target: u32,
        property: u32,
    },
    SelectionClear {
        selection: u32,
    },
    PropertyNewValue {
        window: u32,
        atom: u32,
    },
    PropertyDeleted {
        window: u32,
        atom: u32,
    },
    Other,
}

/// The whole packet's length, from its first 32 bytes.
pub(crate) fn packet_length(head: &[u8; HEAD]) -> Option<usize> {
    let mut reader = Reader::new(head);
    let kind = reader.u8()?;
    if kind != 1 {
        return Some(HEAD);
    }
    reader.skip(3)?;
    let words = usize::try_from(reader.u32()?).ok()?;
    words.checked_mul(4)?.checked_add(HEAD)
}

pub(crate) fn read_packet(bytes: &[u8]) -> Option<Packet> {
    let mut reader = Reader::new(bytes);
    let kind = reader.u8()?;
    let detail = reader.u8()?;
    let sequence = reader.u16()?;
    match kind {
        0 => Some(Packet::Error(XError {
            code: detail,
            sequence,
            value: reader.u32()?,
            minor: reader.u16()?,
            major: reader.u8()?,
        })),
        1 => Some(Packet::Reply { sequence }),
        _ => read_event(kind & 0x7f, reader).map(Packet::Event),
    }
}

/// `reader` is past the first 4 bytes: code, detail and sequence.
fn read_event(code: u8, mut reader: Reader<'_>) -> Option<Event> {
    match code {
        28 => {
            let window = reader.u32()?;
            let atom = reader.u32()?;
            reader.skip(4)?;
            Some(match reader.u8()? {
                0 => Event::PropertyNewValue { window, atom },
                _ => Event::PropertyDeleted { window, atom },
            })
        }
        29 => {
            reader.skip(8)?;
            Some(Event::SelectionClear {
                selection: reader.u32()?,
            })
        }
        30 => {
            let time = reader.u32()?;
            reader.skip(4)?;
            Some(Event::SelectionRequest(SelectionRequest {
                time,
                requestor: reader.u32()?,
                selection: reader.u32()?,
                target: reader.u32()?,
                property: reader.u32()?,
            }))
        }
        31 => {
            reader.skip(4)?;
            Some(Event::SelectionNotify {
                requestor: reader.u32()?,
                selection: reader.u32()?,
                target: reader.u32()?,
                property: reader.u32()?,
            })
        }
        _ => Some(Event::Other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Writer;

    fn head(build: impl FnOnce(&mut Writer)) -> [u8; HEAD] {
        let mut writer = Writer::default();
        build(&mut writer);
        writer.zeros(HEAD.saturating_sub(writer.as_bytes().len()));
        writer.into_bytes().try_into().unwrap()
    }

    #[test]
    fn a_reply_says_how_long_it_is() {
        let reply = head(|w| {
            w.u8(1).u8(0).u16(7).u32(3);
        });
        assert_eq!(packet_length(&reply), Some(44));
        let event = head(|w| {
            w.u8(30).u8(0).u16(7).u32(3);
        });
        assert_eq!(packet_length(&event), Some(32));
    }

    #[test]
    fn errors_name_the_request() {
        let error = head(|w| {
            w.u8(0).u8(3).u16(9).u32(0x55).u16(2).u8(132);
        });
        let expected = XError {
            code: 3,
            sequence: 9,
            value: 0x55,
            major: 132,
            minor: 2,
        };
        assert_eq!(read_packet(&error), Some(Packet::Error(expected)));
    }

    #[test]
    fn a_selection_request_gives_who_wants_what() {
        let request = head(|w| {
            w.u8(30)
                .u8(0)
                .u16(1)
                .u32(100)
                .u32(1)
                .u32(2)
                .u32(3)
                .u32(4)
                .u32(5);
        });
        let expected = Event::SelectionRequest(SelectionRequest {
            time: 100,
            requestor: 2,
            selection: 3,
            target: 4,
            property: 5,
        });
        assert_eq!(read_packet(&request), Some(Packet::Event(expected)));
    }

    #[test]
    fn a_sent_event_reads_like_a_real_one() {
        let notify = head(|w| {
            w.u8(31 | 0x80)
                .u8(0)
                .u16(1)
                .u32(0)
                .u32(8)
                .u32(3)
                .u32(4)
                .u32(5);
        });
        let expected = Event::SelectionNotify {
            requestor: 8,
            selection: 3,
            target: 4,
            property: 5,
        };
        assert_eq!(read_packet(&notify), Some(Packet::Event(expected)));
    }

    #[test]
    fn a_property_change_says_whether_the_value_is_new_or_deleted() {
        let new_value = head(|w| {
            w.u8(28).u8(0).u16(1).u32(8).u32(9).u32(0).u8(0);
        });
        let deleted = head(|w| {
            w.u8(28).u8(0).u16(1).u32(8).u32(9).u32(0).u8(1);
        });
        let changed = Event::PropertyNewValue { window: 8, atom: 9 };
        assert_eq!(read_packet(&new_value), Some(Packet::Event(changed)));
        let gone = Event::PropertyDeleted { window: 8, atom: 9 };
        assert_eq!(read_packet(&deleted), Some(Packet::Event(gone)));
    }
}
