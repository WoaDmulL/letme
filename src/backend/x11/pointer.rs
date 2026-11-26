use super::{Connection, Shared, lock};
use crate::backend::{Direction, Pointer};
use crate::proto::x11::{self as proto, fake};
use crate::{Button, Error, Result};

const ABSOLUTE: u8 = 0;
const RELATIVE: u8 = 1;

/// Buttons 4 to 7 are the wheel: up, down, left and right.
const WHEEL_UP: u8 = 4;
const WHEEL_DOWN: u8 = 5;
const WHEEL_LEFT: u8 = 6;
const WHEEL_RIGHT: u8 = 7;

pub(crate) struct X11Pointer {
    connection: Shared,
    xtest: u8,
}

impl X11Pointer {
    pub(crate) fn new(connection: Shared, xtest: u8) -> Self {
        Self { connection, xtest }
    }
}

impl Pointer for X11Pointer {
    fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        self.motion(ABSOLUTE, x, y)
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.motion(RELATIVE, dx, dy)
    }

    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        let kind = match direction {
            Direction::Press => fake::BUTTON_PRESS,
            Direction::Release => fake::BUTTON_RELEASE,
        };
        let mut connection = lock(&self.connection);
        send_button(&mut connection, self.xtest, kind, number(button))?;
        connection.sync()
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let mut connection = lock(&self.connection);
        let horizontal = if dx < 0 { WHEEL_LEFT } else { WHEEL_RIGHT };
        let vertical = if dy < 0 { WHEEL_UP } else { WHEEL_DOWN };
        for (steps, button) in [(dy, vertical), (dx, horizontal)] {
            for _ in 0..steps.unsigned_abs() {
                send_button(&mut connection, self.xtest, fake::BUTTON_PRESS, button)?;
                send_button(&mut connection, self.xtest, fake::BUTTON_RELEASE, button)?;
            }
        }
        connection.sync()
    }
}

impl X11Pointer {
    fn motion(&mut self, mode: u8, x: i32, y: i32) -> Result<()> {
        let out_of_range = |_too_far| Error::OutOfRange { x, y };
        let (x, y) = (
            i16::try_from(x).map_err(out_of_range)?,
            i16::try_from(y).map_err(out_of_range)?,
        );
        let mut connection = lock(&self.connection);
        connection.send(proto::fake_input(self.xtest, fake::MOTION, mode, x, y))?;
        connection.sync()
    }
}

fn send_button(connection: &mut Connection, xtest: u8, kind: u8, button: u8) -> Result<()> {
    connection
        .send(proto::fake_input(xtest, kind, button, 0, 0))
        .map(|_| ())
}

fn number(button: Button) -> u8 {
    match button {
        Button::Left => 1,
        Button::Middle => 2,
        Button::Right => 3,
        Button::Back => 8,
        Button::Forward => 9,
    }
}
