use letme_sys::{MouseButton, Wheel};

use super::{not_sent, reachable, refused};
use crate::backend::{Direction, Pointer};
use crate::{Button, Error, Result};

/// The pointer through `SendInput`, in physical pixels of the virtual screen. Every move is
/// absolute, so pointer acceleration does not apply.
pub(crate) struct WindowsPointer;

impl Pointer for WindowsPointer {
    fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        reachable(None)?;
        if !letme_sys::is_on_a_monitor(x, y) {
            return Err(Error::OutOfRange { x, y });
        }
        letme_sys::move_pointer(x, y).map_err(|error| not_sent(error, None))
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        let (x, y) = letme_sys::cursor_position().map_err(refused)?;
        let (Some(to_x), Some(to_y)) = (x.checked_add(dx), y.checked_add(dy)) else {
            return Err(Error::OutOfRange {
                x: x.saturating_add(dx),
                y: y.saturating_add(dy),
            });
        };
        self.move_to(to_x, to_y)
    }

    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        let target = letme_sys::window_under_pointer();
        if direction == Direction::Press {
            reachable(target)?;
        }
        letme_sys::send_button(mouse_button(button), super::direction(direction))
            .map_err(|error| not_sent(error, target))
    }

    /// One event per notch, as a mouse wheel sends them.
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let target = letme_sys::window_under_pointer();
        reachable(target)?;
        letme_sys::send_wheel(&notches(dx, dy)).map_err(|error| not_sent(error, target))
    }
}

fn mouse_button(button: Button) -> MouseButton {
    match button {
        Button::Left => MouseButton::Left,
        Button::Middle => MouseButton::Middle,
        Button::Right => MouseButton::Right,
        Button::Back => MouseButton::Back,
        Button::Forward => MouseButton::Forward,
    }
}

fn notches(dx: i32, dy: i32) -> [(Wheel, u32); 2] {
    let vertical = if dy > 0 { Wheel::Down } else { Wheel::Up };
    let horizontal = if dx > 0 { Wheel::Right } else { Wheel::Left };
    [
        (vertical, dy.unsigned_abs()),
        (horizontal, dx.unsigned_abs()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_down_and_right_are_positive_and_go_vertical_first() {
        assert_eq!(notches(2, 3), [(Wheel::Down, 3), (Wheel::Right, 2)]);
        assert_eq!(notches(-1, -4), [(Wheel::Up, 4), (Wheel::Left, 1)]);
        assert_eq!(notches(0, 0)[0].1 + notches(0, 0)[1].1, 0);
    }

    #[test]
    fn back_and_forward_are_the_x_buttons() {
        assert_eq!(mouse_button(Button::Back), MouseButton::Back);
        assert_eq!(mouse_button(Button::Forward), MouseButton::Forward);
    }

    #[test]
    #[ignore = "needs a desktop: reads the pointer position"]
    fn a_move_past_the_coordinate_range_is_out_of_range() {
        let mut pointer = WindowsPointer;
        let error = pointer.move_by(i32::MAX, 0).unwrap_err();
        assert!(
            matches!(error, Error::OutOfRange { x: i32::MAX, .. }),
            "{error:?}"
        );
    }
}
