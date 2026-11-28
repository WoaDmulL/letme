//! `ei_device`: one logical input device, the sub-interfaces it has, and the emulation a sender
//! wraps its events in.

use super::wire::{read_message, request};

/// Opens a group of events; `sequence` must grow with each one.
pub(crate) fn start_emulating(device: u64, last_serial: u32, sequence: u32) -> Option<Vec<u8>> {
    request(device, 1, |args| {
        args.uint(last_serial).uint(sequence);
    })
}

pub(crate) fn stop_emulating(device: u64, last_serial: u32) -> Option<Vec<u8>> {
    request(device, 2, |args| {
        args.uint(last_serial);
    })
}

/// The EIS server applies the events since the last frame together. `micros` is
/// `CLOCK_MONOTONIC` in microseconds.
pub(crate) fn frame(device: u64, last_serial: u32, micros: u64) -> Option<Vec<u8>> {
    request(device, 3, |args| {
        args.uint(last_serial).uint64(micros);
    })
}

/// From version 3, the EIS server resumes a device only after this answer to [`Event::Done`].
pub(crate) fn ready(device: u64) -> Option<Vec<u8>> {
    request(device, 4, |_| {})
}

/// A rectangle of the desktop, in logical pixels, that absolute positions must fall in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Region {
    pub(crate) fn contains(self, x: i32, y: i32) -> bool {
        let within = |start: u32, size: u32, point: i32| {
            u32::try_from(point)
                .ok()
                .and_then(|point| point.checked_sub(start))
                .is_some_and(|offset| offset < size)
        };
        within(self.x, self.width, x) && within(self.y, self.height, y)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    Destroyed {
        serial: u32,
    },
    Region(Region),
    /// The device has the sub-interface `interface` as the object `object`.
    Interface {
        object: u64,
        interface: String,
        version: u32,
    },
    /// The description is complete.
    Done,
    /// The client may send events from now on.
    Resumed {
        serial: u32,
    },
    /// The EIS server drops events from now on and has let go of every key and button.
    Paused {
        serial: u32,
    },
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::Destroyed {
            serial: args.uint()?,
        },
        4 => Event::Region(Region {
            x: args.uint()?,
            y: args.uint()?,
            width: args.uint()?,
            height: args.uint()?,
        }),
        5 => Event::Interface {
            object: args.object()?,
            interface: args.string()?,
            version: args.uint()?,
        },
        6 => Event::Done,
        7 => Event::Resumed {
            serial: args.uint()?,
        },
        8 => Event::Paused {
            serial: args.uint()?,
        },
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::ei::wire::HEADER;

    #[test]
    fn start_emulating_carries_the_last_serial_and_the_sequence() {
        let bytes = start_emulating(7, 41, 2).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!((opcode, args.uint(), args.uint()), (1, Some(41), Some(2)));
    }

    #[test]
    fn stop_emulating_carries_the_last_serial() {
        let bytes = stop_emulating(7, 42).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!((opcode, args.uint()), (2, Some(42)));
    }

    #[test]
    fn a_frame_carries_the_last_serial_and_its_time() {
        let bytes = frame(7, 43, 1_000_001).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(
            (opcode, args.uint(), args.uint64()),
            (3, Some(43), Some(1_000_001))
        );
    }

    #[test]
    fn ready_has_no_arguments() {
        let ready = ready(7).unwrap();
        assert_eq!((read_message(&ready).unwrap().0, ready.len()), (4, HEADER));
    }

    #[test]
    fn a_region_reads_its_offset_and_size_and_skips_its_scale() {
        let bytes = request(7, 4, |args| {
            args.uint(1920).uint(0).uint(1280).uint(1024).float(1.5);
        })
        .unwrap();
        let expected = Region {
            x: 1920,
            y: 0,
            width: 1280,
            height: 1024,
        };
        assert_eq!(event(&bytes), Some(Event::Region(expected)));
    }

    #[test]
    fn an_interface_names_its_object() {
        let bytes = request(7, 5, |args| {
            args.object(0xff00_0000_0000_0009)
                .string("ei_keyboard")
                .uint(1);
        })
        .unwrap();
        let expected = Event::Interface {
            object: 0xff00_0000_0000_0009,
            interface: "ei_keyboard".to_owned(),
            version: 1,
        };
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn done_resumed_and_paused_are_told_apart() {
        let with_serial = |opcode, serial| {
            request(7, opcode, |args| {
                args.uint(serial);
            })
            .unwrap()
        };
        let bare = |opcode| request(7, opcode, |_| {}).unwrap();
        assert_eq!(event(&bare(6)), Some(Event::Done));
        assert_eq!(
            event(&with_serial(7, 3)),
            Some(Event::Resumed { serial: 3 })
        );
        assert_eq!(event(&with_serial(8, 4)), Some(Event::Paused { serial: 4 }));
        assert_eq!(event(&bare(8)), None);
    }

    #[test]
    fn a_region_holds_its_left_and_top_edges_but_not_its_right_and_bottom() {
        let region = Region {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        assert!(region.contains(100, 50));
        assert!(region.contains(899, 649));
        assert!(!region.contains(900, 300));
        assert!(!region.contains(300, 650));
        assert!(!region.contains(99, 300));
        assert!(!region.contains(-1, -1));
    }
}
