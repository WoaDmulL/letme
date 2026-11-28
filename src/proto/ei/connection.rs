//! `ei_connection`, the top object after the handshake, and its `ei_callback` and `ei_pingpong`
//! objects.

use super::Interface;
use super::wire::{read_message, request};

/// The EIS server answers on `callback` once it handled every earlier request.
pub(crate) fn sync(connection: u64, callback: u64) -> Option<Vec<u8>> {
    request(connection, 0, |args| {
        args.object(callback).uint(Interface::Callback.version());
    })
}

/// The answer to [`Event::Ping`].
pub(crate) fn pong(pingpong: u64) -> Option<Vec<u8>> {
    request(pingpong, 0, |args| {
        args.uint64(0);
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// The EIS server closes the connection after it. `reason` 0 is on purpose, such as the user
    /// ending the session; any other is an error.
    Disconnected {
        reason: u32,
        explanation: String,
    },
    Seat {
        seat: u64,
        version: u32,
    },
    /// A request named `object`, which the EIS server had already destroyed, so the server
    /// dropped it.
    InvalidObject {
        serial: u32,
        object: u64,
    },
    /// The client must answer with [`pong`] on `pingpong`.
    Ping {
        pingpong: u64,
    },
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => {
            args.uint()?;
            Event::Disconnected {
                reason: args.uint()?,
                explanation: args.string()?,
            }
        }
        1 => Event::Seat {
            seat: args.object()?,
            version: args.uint()?,
        },
        2 => Event::InvalidObject {
            serial: args.uint()?,
            object: args.uint64()?,
        },
        3 => Event::Ping {
            pingpong: args.object()?,
        },
        _ => Event::Other,
    })
}

/// Whether `message` is `ei_callback.done`, the callback's only event.
pub(crate) fn is_done(message: &[u8]) -> Option<bool> {
    read_message(message).map(|(opcode, _)| opcode == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_creates_a_version_1_callback() {
        let bytes = sync(0xff00_0000_0000_0000, 3).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(opcode, 0);
        assert_eq!(args.object(), Some(3));
        assert_eq!(args.uint(), Some(1));
    }

    #[test]
    fn a_pong_carries_zero_data() {
        let bytes = pong(0xff00_0000_0000_0007).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!((opcode, args.uint64()), (0, Some(0)));
    }

    #[test]
    fn a_disconnection_gives_its_reason_and_explanation() {
        let bytes = request(1, 0, |args| {
            args.uint(9).uint(3).string("invalid object");
        })
        .unwrap();
        let expected = Event::Disconnected {
            reason: 3,
            explanation: "invalid object".to_owned(),
        };
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn a_disconnection_without_an_explanation_has_an_empty_one() {
        let bytes = request(1, 0, |args| {
            args.uint(9).uint(0).uint(0);
        })
        .unwrap();
        let expected = Event::Disconnected {
            reason: 0,
            explanation: String::new(),
        };
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn an_invalid_object_names_the_object_after_the_serial() {
        let bytes = request(1, 2, |args| {
            args.uint(7).uint64(0xff00_0000_0000_0010);
        })
        .unwrap();
        let expected = Event::InvalidObject {
            serial: 7,
            object: 0xff00_0000_0000_0010,
        };
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn seat_and_ping_give_their_new_objects() {
        let seat = request(1, 1, |args| {
            args.object(0xff00_0000_0000_0001).uint(1);
        })
        .unwrap();
        let new_seat = Event::Seat {
            seat: 0xff00_0000_0000_0001,
            version: 1,
        };
        assert_eq!(event(&seat), Some(new_seat));
        let ping = request(1, 3, |args| {
            args.object(0xff00_0000_0000_0002).uint(1);
        })
        .unwrap();
        let pingpong = Event::Ping {
            pingpong: 0xff00_0000_0000_0002,
        };
        assert_eq!(event(&ping), Some(pingpong));
    }
}
