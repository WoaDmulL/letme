//! `ei_seat`: a set of devices, and the capabilities a client binds to get them.

use super::wire::{read_message, request};

/// Asks for devices with the capabilities in `mask`, an OR of the masks of
/// [`Event::Capability`].
pub(crate) fn bind(seat: u64, mask: u64) -> Option<Vec<u8>> {
    request(seat, 1, |args| {
        args.uint64(mask);
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Destroyed {
        serial: u32,
    },
    /// The seat offers devices with `interface`, bound by `mask`.
    Capability {
        mask: u64,
        interface: String,
    },
    /// The capabilities are complete.
    Done,
    Device {
        device: u64,
        version: u32,
    },
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::Destroyed {
            serial: args.uint()?,
        },
        2 => Event::Capability {
            mask: args.uint64()?,
            interface: args.string()?,
        },
        3 => Event::Done,
        4 => Event::Device {
            device: args.object()?,
            version: args.uint()?,
        },
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_is_the_second_request_with_a_64_bit_mask() {
        let bytes = bind(4, 0x1_0000_0005).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!((opcode, args.uint64()), (1, Some(0x1_0000_0005)));
    }

    #[test]
    fn a_capability_names_its_mask_and_interface() {
        let bytes = request(4, 2, |args| {
            args.uint64(4).string("ei_keyboard");
        })
        .unwrap();
        let expected = Event::Capability {
            mask: 4,
            interface: "ei_keyboard".to_owned(),
        };
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn the_seat_name_is_not_used_and_done_ends_the_capabilities() {
        let name = request(4, 1, |args| {
            args.string("default");
        })
        .unwrap();
        assert_eq!(event(&name), Some(Event::Other));
        assert_eq!(event(&request(4, 3, |_| {}).unwrap()), Some(Event::Done));
    }

    #[test]
    fn a_device_gives_its_object_and_version() {
        let bytes = request(4, 4, |args| {
            args.object(0xff00_0000_0000_0003).uint(3);
        })
        .unwrap();
        let expected = Event::Device {
            device: 0xff00_0000_0000_0003,
            version: 3,
        };
        assert_eq!(event(&bytes), Some(expected));
    }
}
