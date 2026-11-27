//! `zxdg_output_v1`: where an output sits in the layout, in logical pixels.

use crate::proto::wire::{read_message, request};

/// A request to `zxdg_output_manager_v1`: `id` describes `output`.
pub(crate) fn get_xdg_output(manager: u32, id: u32, output: u32) -> Option<Vec<u8>> {
    request(manager, 1, |args| {
        args.object(id).object(output);
    })
}

pub(crate) fn destroy(xdg_output: u32) -> Option<Vec<u8>> {
    request(xdg_output, 0, |_| {})
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Event {
    Position { x: i32, y: i32 },
    Size { width: i32, height: i32 },
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::Position {
            x: args.int()?,
            y: args.int()?,
        },
        1 => Event::Size {
            width: args.int()?,
            height: args.int()?,
        },
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_and_size_are_signed_logical_pixels() {
        let position = request(9, 0, |args| {
            args.int(-1920).int(0);
        })
        .unwrap();
        assert_eq!(event(&position), Some(Event::Position { x: -1920, y: 0 }));
        let done = request(9, 2, |_| {}).unwrap();
        assert_eq!(event(&done), Some(Event::Other));
    }
}
