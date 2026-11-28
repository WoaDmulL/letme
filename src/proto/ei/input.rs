//! A device's sub-interfaces: `ei_pointer`, `ei_pointer_absolute`, `ei_scroll`, `ei_button`,
//! `ei_keyboard` and `ei_text`. Positions and motion are in logical pixels.

use super::wire::{read_message, request};

/// The keymap type of an XKB keymap in text form.
const XKB: u32 = 1;
/// One wheel step, in the units of `ei_scroll.scroll_discrete`.
const WHEEL_STEP: i32 = 120;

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

pub(crate) fn motion_relative(pointer: u64, dx: f32, dy: f32) -> Option<Vec<u8>> {
    request(pointer, 1, |args| {
        args.float(dx).float(dy);
    })
}

/// The position must fall in one of the device's regions, or the EIS server drops it.
pub(crate) fn motion_absolute(pointer: u64, x: f32, y: f32) -> Option<Vec<u8>> {
    request(pointer, 1, |args| {
        args.float(x).float(y);
    })
}

/// Wheel steps; positive `dy` scrolls down and positive `dx` right.
pub(crate) fn scroll_discrete(scroll: u64, dx: i32, dy: i32) -> Option<Vec<u8>> {
    request(scroll, 2, |args| {
        args.int(dx.saturating_mul(WHEEL_STEP))
            .int(dy.saturating_mul(WHEEL_STEP));
    })
}

/// Smooth scrolling, in logical pixels.
#[cfg(test)]
pub(crate) fn scroll(scroll: u64, dx: f32, dy: f32) -> Option<Vec<u8>> {
    request(scroll, 1, |args| {
        args.float(dx).float(dy);
    })
}

/// Ends a smooth scroll on the axes given, as lifting the fingers off a touchpad does.
#[cfg(test)]
pub(crate) fn scroll_stop(scroll: u64, x: bool, y: bool) -> Option<Vec<u8>> {
    request(scroll, 3, |args| {
        args.uint(x.into()).uint(y.into()).uint(0);
    })
}

/// `code` is the evdev code, such as `BTN_LEFT` (0x110).
pub(crate) fn button(button: u64, code: u32, state: State) -> Option<Vec<u8>> {
    request(button, 1, |args| {
        args.uint(code).uint(state.value());
    })
}

/// `code` is the evdev code: the XKB keycode less 8.
pub(crate) fn key(keyboard: u64, code: u32, state: State) -> Option<Vec<u8>> {
    request(keyboard, 1, |args| {
        args.uint(code).uint(state.value());
    })
}

/// An XKB keysym for the server to type. `KWin` puts a keysym its keymap lacks on a spare key.
/// A frame with it holds no `ei_keyboard.key`.
pub(crate) fn text_keysym(text: u64, keysym: u32, state: State) -> Option<Vec<u8>> {
    request(text, 1, |args| {
        args.uint(keysym).uint(state.value());
    })
}

/// The modifier state of a keyboard, as masks of the keymap's modifiers, and its layout group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Modifiers {
    pub(crate) depressed: u32,
    pub(crate) locked: u32,
    pub(crate) latched: u32,
    pub(crate) group: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// The EIS server removed the sub-interface.
    Destroyed {
        serial: u32,
    },
    /// A keymap of `size` bytes, in the file descriptor that came with the event. `xkb` is
    /// whether it is an XKB keymap in text form, the only type libei 1.6.0 has.
    Keymap {
        size: u32,
        xkb: bool,
    },
    Modifiers {
        serial: u32,
        modifiers: Modifiers,
    },
    Other,
}

/// The events of `ei_pointer`, `ei_pointer_absolute`, `ei_scroll`, `ei_button` and `ei_text` that
/// a sender gets.
pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::Destroyed {
            serial: args.uint()?,
        },
        _ => Event::Other,
    })
}

/// The events of `ei_keyboard` that a sender gets.
pub(crate) fn keyboard_event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        1 => {
            let xkb = args.uint()? == XKB;
            Event::Keymap {
                size: args.uint()?,
                xkb,
            }
        }
        3 => Event::Modifiers {
            serial: args.uint()?,
            modifiers: Modifiers {
                depressed: args.uint()?,
                locked: args.uint()?,
                latched: args.uint()?,
                group: args.uint()?,
            },
        },
        _ => event(message)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_is_two_floats() {
        for bytes in [
            motion_relative(9, 10.0, -5.0).unwrap(),
            motion_absolute(9, 10.0, -5.0).unwrap(),
        ] {
            let (opcode, mut args) = read_message(&bytes).unwrap();
            assert_eq!(
                (opcode, args.float(), args.float()),
                (1, Some(10.0), Some(-5.0))
            );
        }
    }

    #[test]
    fn a_wheel_step_is_120_units() {
        let bytes = scroll_discrete(9, -1, 2).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!((opcode, args.int(), args.int()), (2, Some(-120), Some(240)));
    }

    #[test]
    fn too_many_wheel_steps_scroll_as_far_as_the_units_go() {
        let bytes = scroll_discrete(9, 0, i32::MAX).unwrap();
        let (_, mut args) = read_message(&bytes).unwrap();
        assert_eq!((args.int(), args.int()), (Some(0), Some(i32::MAX)));
    }

    #[test]
    fn smooth_scrolling_is_two_floats() {
        let bytes = scroll(9, 0.0, 3.5).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(
            (opcode, args.float(), args.float()),
            (1, Some(0.0), Some(3.5))
        );
    }

    #[test]
    fn a_scroll_stop_names_its_axes() {
        let bytes = scroll_stop(9, false, true).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(
            (opcode, args.uint(), args.uint(), args.uint()),
            (3, Some(0), Some(1), Some(0))
        );
    }

    #[test]
    fn a_key_names_its_code_and_state() {
        let bytes = key(9, 30, State::Pressed).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!((opcode, args.uint(), args.uint()), (1, Some(30), Some(1)));
    }

    #[test]
    fn a_text_keysym_is_the_second_request_with_the_keysym_and_state() {
        let bytes = text_keysym(9, 0x0100_0444, State::Pressed).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(
            (opcode, args.uint(), args.uint()),
            (1, Some(0x0100_0444), Some(1))
        );
    }

    #[test]
    fn a_button_names_its_code_and_state() {
        let bytes = button(9, 0x110, State::Released).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(
            (opcode, args.uint(), args.uint()),
            (1, Some(0x110), Some(0))
        );
    }

    #[test]
    fn the_modifiers_event_lists_depressed_then_locked_then_latched() {
        let bytes = request(9, 3, |args| {
            args.uint(7).uint(1).uint(2).uint(0).uint(1);
        })
        .unwrap();
        let expected = Event::Modifiers {
            serial: 7,
            modifiers: Modifiers {
                depressed: 1,
                locked: 2,
                latched: 0,
                group: 1,
            },
        };
        assert_eq!(keyboard_event(&bytes), Some(expected));
    }

    #[test]
    fn a_keymap_tells_its_size_and_whether_it_is_xkb() {
        let keymap = |kind: u32| {
            let bytes = request(9, 1, |args| {
                args.uint(kind).uint(4096);
            })
            .unwrap();
            keyboard_event(&bytes)
        };
        let xkb = Event::Keymap {
            size: 4096,
            xkb: true,
        };
        let other = Event::Keymap {
            size: 4096,
            xkb: false,
        };
        assert_eq!((keymap(1), keymap(2)), (Some(xkb), Some(other)));
    }

    #[test]
    fn every_sub_interface_is_destroyed_by_its_first_event() {
        let bytes = request(9, 0, |args| {
            args.uint(12);
        })
        .unwrap();
        assert_eq!(event(&bytes), Some(Event::Destroyed { serial: 12 }));
        assert_eq!(
            keyboard_event(&bytes),
            Some(Event::Destroyed { serial: 12 })
        );
        let motion = motion_relative(9, 1.0, 1.0).unwrap();
        assert_eq!(event(&motion), Some(Event::Other));
    }
}
