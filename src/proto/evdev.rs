//! Linux input event codes, from `<linux/input-event-codes.h>`.

use crate::Button;

/// `EV_KEY`: a key or button goes down (1) or up (0).
pub(crate) const KEY: u16 = 1;
/// `EV_REL`: a relative axis moves.
pub(crate) const RELATIVE: u16 = 2;

pub(crate) const KEY_LEFTSHIFT: u16 = 42;

pub(crate) const REL_X: u16 = 0;
pub(crate) const REL_Y: u16 = 1;
/// Positive is right.
pub(crate) const REL_HWHEEL: u16 = 6;
/// Positive is up, away from the user.
pub(crate) const REL_WHEEL: u16 = 8;

/// The code of every [`Button`].
pub(crate) const BUTTONS: [u16; 5] = [
    button_code(Button::Left),
    button_code(Button::Right),
    button_code(Button::Middle),
    button_code(Button::Back),
    button_code(Button::Forward),
];

pub(crate) const fn button_code(button: Button) -> u16 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

/// [`button_code`] in the 32 bits that Wayland and libei carry it in.
pub(crate) fn button_code_u32(button: Button) -> u32 {
    u32::from(button_code(button))
}
