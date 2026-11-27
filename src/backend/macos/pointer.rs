use std::time::{Duration, Instant};

use super::{Shared, refused, require};
use crate::backend::{Direction, Pointer};
use crate::{Button, Error, Result};

pub(crate) struct MacosPointer {
    permission: Shared,
    /// The buttons [`Pointer::button`] holds down, in the order pressed.
    held: Vec<Press>,
    /// The last press, which the next one can continue into a double or triple click.
    last: Option<Press>,
}

impl MacosPointer {
    pub(crate) fn new(permission: Shared) -> Self {
        Self {
            permission,
            held: Vec::new(),
            last: None,
        }
    }
}

impl Pointer for MacosPointer {
    fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        require(&self.permission)?;
        self.motion(f64::from(x), f64::from(y))
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        require(&self.permission)?;
        let (x, y) = letme_sys::pointer_location().map_err(refused)?;
        self.motion(x + f64::from(dx), y + f64::from(dy))
    }

    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        require(&self.permission)?;
        let (x, y) = letme_sys::pointer_location().map_err(refused)?;
        let number = number(button);
        match direction {
            Direction::Press => self.press(number, x, y),
            Direction::Release => self.release(number, x, y),
        }
    }

    /// One event per wheel step, as a mouse wheel sends them.
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        require(&self.permission)?;
        for _ in 0..dy.unsigned_abs() {
            letme_sys::post_scroll(wheel_step(dy), 0).map_err(refused)?;
        }
        for _ in 0..dx.unsigned_abs() {
            letme_sys::post_scroll(0, wheel_step(dx)).map_err(refused)?;
        }
        Ok(())
    }
}

impl MacosPointer {
    fn motion(&mut self, x: f64, y: f64) -> Result<()> {
        if !letme_sys::is_on_a_display(x, y) {
            return Err(Error::OutOfRange {
                x: whole(x),
                y: whole(y),
            });
        }
        let dragging = self.held.first().map(|press| press.button);
        letme_sys::post_motion(x, y, dragging).map_err(refused)
    }

    fn press(&mut self, button: u32, x: f64, y: f64) -> Result<()> {
        let interval = letme_sys::double_click_interval().map_err(refused)?;
        let spot = (whole(x), whole(y));
        let press = Press::new(button, spot, Instant::now(), self.last.as_ref(), interval);
        letme_sys::post_button(button, letme_sys::Direction::Press, x, y, press.clicks)
            .map_err(refused)?;
        self.held.push(press);
        self.last = Some(press);
        Ok(())
    }

    /// A release carries the click state of its press.
    fn release(&mut self, button: u32, x: f64, y: f64) -> Result<()> {
        let pressed = self.held.iter().find(|press| press.button == button);
        let clicks = pressed.map_or(1, |press| press.clicks);
        letme_sys::post_button(button, letme_sys::Direction::Release, x, y, clicks)
            .map_err(refused)?;
        self.held.retain(|press| press.button != button);
        Ok(())
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "`as` saturates a position outside `i32`; only an error or a click's spot shows it"
)]
fn whole(point: f64) -> i32 {
    point.round() as i32
}

fn number(button: Button) -> u32 {
    match button {
        Button::Left => 0,
        Button::Right => 1,
        Button::Middle => 2,
        Button::Back => 3,
        Button::Forward => 4,
    }
}

/// A button going down, by CoreGraphics number, at a spot in whole points.
#[derive(Clone, Copy)]
struct Press {
    button: u32,
    at: Instant,
    spot: (i32, i32),
    /// The click state apps read: 2 for the second press of a double click.
    clicks: i64,
}

impl Press {
    /// One click more than `last` when that was the same button at the same spot at most
    /// `interval` earlier; otherwise a single click.
    fn new(
        button: u32,
        spot: (i32, i32),
        at: Instant,
        last: Option<&Self>,
        interval: Duration,
    ) -> Self {
        let continued = last.filter(|press| {
            press.button == button && press.spot == spot && at.duration_since(press.at) <= interval
        });
        let clicks = continued.map_or(1, |press| press.clicks.saturating_add(1));
        Self {
            button,
            at,
            spot,
            clicks,
        }
    }
}

/// CoreGraphics counts a step up or left as positive; `letme` counts down and right.
fn wheel_step(steps: i32) -> i32 {
    if steps < 0 { 1 } else { -1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT: (i32, i32) = (10, 20);

    fn after(start: Instant) -> Instant {
        loop {
            let now = Instant::now();
            if now > start {
                return now;
            }
        }
    }

    #[test]
    fn presses_of_one_button_at_one_spot_within_the_interval_count_up() {
        let start = Instant::now();
        let first = Press::new(0, SPOT, start, None, Duration::MAX);
        let second = Press::new(0, SPOT, after(start), Some(&first), Duration::MAX);
        let third = Press::new(0, SPOT, after(second.at), Some(&second), Duration::MAX);
        assert_eq!([first.clicks, second.clicks, third.clicks], [1, 2, 3]);
    }

    #[test]
    fn a_late_press_a_press_elsewhere_or_of_another_button_is_a_single_click() {
        let start = Instant::now();
        let first = Press::new(0, SPOT, start, None, Duration::ZERO);
        let late = Press::new(0, SPOT, after(start), Some(&first), Duration::ZERO);
        let moved = Press::new(0, (11, 20), start, Some(&first), Duration::MAX);
        let other = Press::new(1, SPOT, start, Some(&first), Duration::MAX);
        assert_eq!([late.clicks, moved.clicks, other.clicks], [1, 1, 1]);
    }

    #[test]
    fn letme_counts_wheel_steps_down_and_right_and_core_graphics_up_and_left() {
        assert_eq!(wheel_step(3), -1);
        assert_eq!(wheel_step(-2), 1);
    }

    #[test]
    fn a_position_past_the_i32_range_reports_the_nearest_one() {
        assert_eq!(whole(1e12), i32::MAX);
        assert_eq!(whole(-4.6), -5);
    }
}
