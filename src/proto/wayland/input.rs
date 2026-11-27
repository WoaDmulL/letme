//! `zwp_virtual_keyboard_v1` and `zwlr_virtual_pointer_v1`: a keyboard and a pointer that the
//! client drives.

use crate::proto::wire::request;

const XKB_V1: u32 = 1;

/// The state of a key or a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Released,
    Pressed,
}

impl State {
    fn value(self) -> u32 {
        match self {
            Self::Released => 0,
            Self::Pressed => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    Vertical,
    Horizontal,
}

pub(crate) fn create_virtual_keyboard(manager: u32, seat: u32, id: u32) -> Option<Vec<u8>> {
    request(manager, 0, |args| {
        args.object(seat).object(id);
    })
}

/// The keymap travels as a file descriptor beside the message.
pub(crate) fn keymap(keyboard: u32, size: u32) -> Option<Vec<u8>> {
    request(keyboard, 0, |args| {
        args.uint(XKB_V1).uint(size);
    })
}

/// `code` is the evdev code.
pub(crate) fn key(keyboard: u32, time: u32, code: u32, state: State) -> Option<Vec<u8>> {
    request(keyboard, 1, |args| {
        args.uint(time).uint(code).uint(state.value());
    })
}

/// The modifiers held, as a mask of the keymap's real modifiers. The compositor does not derive
/// them from a virtual keyboard's keys.
pub(crate) fn modifiers(keyboard: u32, depressed: u32) -> Option<Vec<u8>> {
    request(keyboard, 2, |args| {
        args.uint(depressed).uint(0).uint(0).uint(0);
    })
}

/// `seat` 0 lets the compositor pick.
pub(crate) fn create_virtual_pointer(manager: u32, seat: u32, id: u32) -> Option<Vec<u8>> {
    request(manager, 0, |args| {
        args.object(seat).object(id);
    })
}

pub(crate) fn motion(pointer: u32, time: u32, dx: i32, dy: i32) -> Option<Vec<u8>> {
    request(pointer, 0, |args| {
        args.uint(time).fixed(dx).fixed(dy);
    })
}

/// A position as a fraction of the layout: `x` of `width`, `y` of `height`.
pub(crate) fn motion_absolute(
    pointer: u32,
    time: u32,
    (x, y): (u32, u32),
    (width, height): (u32, u32),
) -> Option<Vec<u8>> {
    request(pointer, 1, |args| {
        args.uint(time).uint(x).uint(y).uint(width).uint(height);
    })
}

/// `code` is the evdev code, such as `BTN_LEFT` (0x110).
pub(crate) fn button(pointer: u32, time: u32, code: u32, state: State) -> Option<Vec<u8>> {
    request(pointer, 2, |args| {
        args.uint(time).uint(code).uint(state.value());
    })
}

/// The scroll events up to the next frame come from a wheel.
pub(crate) fn axis_source_wheel(pointer: u32) -> Option<Vec<u8>> {
    request(pointer, 5, |args| {
        args.uint(0);
    })
}

/// Wheel steps: one step scrolls 15 units, as a mouse wheel's click does.
pub(crate) fn axis_discrete(pointer: u32, time: u32, axis: Axis, steps: i32) -> Option<Vec<u8>> {
    const UNITS_PER_STEP: i32 = 15;
    let axis = match axis {
        Axis::Vertical => 0,
        Axis::Horizontal => 1,
    };
    request(pointer, 7, |args| {
        args.uint(time)
            .uint(axis)
            .fixed(steps.saturating_mul(UNITS_PER_STEP))
            .int(steps);
    })
}

/// Ends a group of pointer events that belong together.
pub(crate) fn frame(pointer: u32) -> Option<Vec<u8>> {
    request(pointer, 4, |_| {})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::wire::read_message;

    #[test]
    fn a_key_names_its_time_code_and_state() {
        let bytes = key(5, 100, 30, State::Pressed).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(opcode, 1);
        assert_eq!(
            [args.uint(), args.uint(), args.uint()],
            [Some(100), Some(30), Some(1)]
        );
    }

    #[test]
    fn a_released_button_has_state_0() {
        let bytes = button(6, 0, 0x110, State::Released).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(opcode, 2);
        assert_eq!(
            [args.uint(), args.uint(), args.uint()],
            [Some(0), Some(0x110), Some(0)]
        );
    }

    #[test]
    fn a_wheel_step_is_fifteen_units_and_one_discrete_step() {
        let bytes = axis_discrete(6, 0, Axis::Horizontal, -2).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(opcode, 7);
        assert_eq!(args.uint(), Some(0));
        assert_eq!(args.uint(), Some(1));
        assert_eq!(args.int(), Some(-30 * 256));
        assert_eq!(args.int(), Some(-2));
    }
}
