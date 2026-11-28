use super::connection::{Connection, removed};
use super::devices::POINTER;
use super::{Shared, lock};
use crate::backend::{Direction, Pointer};
use crate::proto::ei::Interface;
use crate::proto::ei::input::{self, State};
use crate::proto::evdev;
use crate::{Button, Capability, Error, Operation, Result};

/// The pointer through the EIS server's pointer devices. A server can split them, as libei's
/// demo server does: one moves by deltas, one to positions within its regions, in logical
/// pixels of the desktop. Clicks and scrolling go to the device that moved last.
pub(crate) struct EiPointer {
    connection: Shared,
    last: Option<u64>,
    /// Each button [`Pointer::button`] pressed, and the device it went to.
    held: Vec<(Button, u64)>,
}

impl EiPointer {
    pub(crate) fn new(connection: Shared) -> Self {
        Self {
            connection,
            last: None,
            held: Vec::new(),
        }
    }
}

impl Pointer for EiPointer {
    /// A position outside 0 to 65535 is out of range: no region reaches it, and an `f32` holds
    /// each value from 0 to 65535 exactly.
    fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        let shared = self.connection.clone();
        let mut connection = lock(&shared);
        connection.roundtrip()?;
        let (Ok(left), Ok(top)) = (u16::try_from(x), u16::try_from(y)) else {
            return Err(Error::OutOfRange { x, y });
        };
        reachable(&connection, x, y)?;
        let device =
            connection.resumed(Capability::Pointer, |connection| reaching(connection, x, y))?;
        let object = object(&connection, device, Interface::PointerAbsolute)?;
        let motion = input::motion_absolute(object, f32::from(left), f32::from(top));
        self.last = Some(device);
        self.send(&mut connection, device, motion)
    }

    /// A delta past ±32767 moves ±32767.
    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        let shared = self.connection.clone();
        let mut connection = lock(&shared);
        connection.roundtrip()?;
        let (device, object) =
            self.resumed(&mut connection, Interface::Pointer, Operation::MoveBy)?;
        let delta = |delta: i32| {
            let clamped = delta.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
            f32::from(i16::try_from(clamped).unwrap_or_default())
        };
        self.last = Some(device);
        let motion = input::motion_relative(object, delta(dx), delta(dy));
        self.send(&mut connection, device, motion)
    }

    /// A button `letme` did not press is not down on its device, so its release sends nothing.
    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        let shared = self.connection.clone();
        let mut connection = lock(&shared);
        connection.roundtrip()?;
        match direction {
            Direction::Press => {
                let (device, object) =
                    self.resumed(&mut connection, Interface::Button, Operation::Click)?;
                // Held while the press goes out, so `send` keeps the device emulating.
                self.held.push((button, device));
                let event = input::button(object, evdev::button_code_u32(button), State::Pressed);
                let pressed = self.send(&mut connection, device, event);
                if pressed.is_err() {
                    self.held.pop();
                }
                pressed
            }
            Direction::Release => self.release(&mut connection, button),
        }
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let shared = self.connection.clone();
        let mut connection = lock(&shared);
        connection.roundtrip()?;
        let (device, object) =
            self.resumed(&mut connection, Interface::Scroll, Operation::Scroll)?;
        self.send(
            &mut connection,
            device,
            input::scroll_discrete(object, dx, dy),
        )
    }
}

impl EiPointer {
    /// The device [`EiPointer::pick`] picks, once resumed, and its object of `interface`.
    /// `operation` fails at once when the server gives pointers but none with `interface`.
    fn resumed(
        &self,
        connection: &mut Connection,
        interface: Interface,
        operation: Operation,
    ) -> Result<(u64, u64)> {
        if !offers(connection, &[interface]) && offers(connection, &POINTER) {
            return Err(Error::UnsupportedOperation(operation));
        }
        let device = connection.resumed(Capability::Pointer, |connection| {
            self.pick(connection, interface)
        })?;
        Ok((device, object(connection, device, interface)?))
    }

    /// The device that moved last when it has `interface`, else the first that has it.
    fn pick(&self, connection: &Connection, interface: Interface) -> Option<u64> {
        let usable = |id: u64| {
            let device = connection.device(id).filter(|device| device.done)?;
            device.has(interface).then_some(id)
        };
        let first = || {
            connection
                .devices()
                .iter()
                .find_map(|device| usable(device.id))
        };
        self.last.and_then(usable).or_else(first)
    }

    /// A paused or removed device has let go of its buttons already.
    fn release(&mut self, connection: &mut Connection, button: Button) -> Result<()> {
        let Some(index) = self.held.iter().rposition(|&(held, _)| held == button) else {
            return Ok(());
        };
        let (_, device) = self.held.remove(index);
        let object = connection
            .device(device)
            .filter(|device| device.resumed)
            .and_then(|device| device.object(Interface::Button));
        let Some(object) = object else {
            return Ok(());
        };
        let event = input::button(object, evdev::button_code_u32(button), State::Released);
        self.send(connection, device, event)
    }

    /// `device` is resumed: nothing was read since [`Connection::resumed`] said so.
    fn send(&self, connection: &mut Connection, device: u64, event: Option<Vec<u8>>) -> Result<()> {
        connection.start_emulating(device)?;
        connection.send_frame(device, event)?;
        if self.held.iter().all(|&(_, held)| held != device) {
            connection.stop_emulating(device)?;
        }
        connection.roundtrip()
    }
}

/// Fails at once for a position no device can reach: outside every region of the absolute
/// devices, or on a server whose pointers only move by deltas. With no pointer at all, the server
/// removed them, and [`Connection::resumed`] waits for others.
fn reachable(connection: &Connection, x: i32, y: i32) -> Result<()> {
    if reaching(connection, x, y).is_some() || !offers(connection, &POINTER) {
        return Ok(());
    }
    if offers(connection, &[Interface::PointerAbsolute]) {
        Err(Error::OutOfRange { x, y })
    } else {
        Err(Error::UnsupportedOperation(Operation::MoveTo))
    }
}

fn reaching(connection: &Connection, x: i32, y: i32) -> Option<u64> {
    let devices = connection.devices();
    let device = devices
        .iter()
        .find(|device| device.done && device.reaches(x, y))?;
    Some(device.id)
}

fn offers(connection: &Connection, interfaces: &[Interface]) -> bool {
    let devices = connection.devices();
    devices
        .iter()
        .any(|device| interfaces.iter().any(|&interface| device.has(interface)))
}

/// The device was resumed and nothing was read since, so it still has `interface`.
fn object(connection: &Connection, device: u64, interface: Interface) -> Result<u64> {
    connection
        .device(device)
        .and_then(|device| device.object(interface))
        .ok_or_else(|| removed(Capability::Pointer))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{
        self, ABSOLUTE, ABSOLUTE_BUTTON, ABSOLUTE_DEVICE, Log, POINTER, POINTER_BUTTON,
        POINTER_DEVICE, POINTER_SCROLL, Reply, SEAT, Setup,
    };
    use super::*;

    fn pointer() -> (EiPointer, Log) {
        let (stream, log) = fake_server::serve(Setup::default());
        let connection = Connection::open(stream, "letme-test").unwrap();
        (EiPointer::new(Arc::new(Mutex::new(connection))), log)
    }

    /// The two floats of each motion request on `object`.
    fn motions(log: &Log, object: u64) -> Vec<(f32, f32)> {
        let requests = log.requests();
        let motions = requests.iter().filter(|request| request.is(object, 1));
        motions
            .map(|request| {
                let mut args = request.args();
                (args.float().unwrap(), args.float().unwrap())
            })
            .collect()
    }

    /// Each button request on `object`: evdev code and whether it was a press.
    fn buttons(log: &Log, object: u64) -> Vec<(u32, bool)> {
        let requests = log.requests();
        let buttons = requests.iter().filter(|request| request.is(object, 1));
        buttons
            .map(|request| {
                let mut args = request.args();
                (args.uint().unwrap(), args.uint() == Some(1))
            })
            .collect()
    }

    #[test]
    fn a_position_goes_to_the_device_whose_region_holds_it() {
        let (mut pointer, log) = pointer();
        pointer.move_to(1919, 1079).unwrap();
        assert_eq!(motions(&log, ABSOLUTE), [(1919.0, 1079.0)]);
    }

    #[test]
    fn a_position_outside_every_region_is_out_of_range() {
        let (mut pointer, log) = pointer();
        for (x, y) in [(1920, 0), (0, 1080), (-1, 5), (70_000, 5)] {
            let error = pointer.move_to(x, y).unwrap_err();
            assert!(matches!(error, Error::OutOfRange { .. }), "{error:?}");
        }
        assert!(motions(&log, ABSOLUTE).is_empty());
    }

    #[test]
    fn a_position_is_an_operation_a_server_without_an_absolute_device_lacks() {
        let (stream, log) = fake_server::serve_with(Setup::default(), |request, _| {
            if !request.is(SEAT, 1) {
                return Reply::default();
            }
            Reply::of(vec![fake_server::serial_event(ABSOLUTE_DEVICE, 0)])
        });
        let connection = Connection::open(stream, "letme-test").unwrap();
        let mut pointer = EiPointer::new(Arc::new(Mutex::new(connection)));
        let error = pointer.move_to(10, 10).unwrap_err();
        assert!(
            matches!(error, Error::UnsupportedOperation(Operation::MoveTo)),
            "{error:?}"
        );
        pointer.move_by(1, 1).unwrap();
        assert_eq!(motions(&log, POINTER), [(1.0, 1.0)]);
    }

    #[test]
    fn motion_by_a_delta_goes_to_the_relative_device() {
        let (mut pointer, log) = pointer();
        pointer.move_by(5, -3).unwrap();
        pointer.move_by(40_000, 0).unwrap();
        assert_eq!(motions(&log, POINTER), [(5.0, -3.0), (32767.0, 0.0)]);
    }

    #[test]
    fn a_click_goes_to_the_device_that_moved_last() {
        let (mut pointer, log) = pointer();
        pointer.move_to(10, 10).unwrap();
        pointer.button(Button::Left, Direction::Press).unwrap();
        pointer.button(Button::Left, Direction::Release).unwrap();
        pointer.move_by(1, 1).unwrap();
        pointer.button(Button::Right, Direction::Press).unwrap();
        pointer.button(Button::Right, Direction::Release).unwrap();
        assert_eq!(
            buttons(&log, ABSOLUTE_BUTTON),
            [(0x110, true), (0x110, false)]
        );
        assert_eq!(
            buttons(&log, POINTER_BUTTON),
            [(0x111, true), (0x111, false)]
        );
    }

    #[test]
    fn a_button_letme_did_not_press_sends_no_release() {
        let (mut pointer, log) = pointer();
        pointer.button(Button::Middle, Direction::Release).unwrap();
        assert!(buttons(&log, POINTER_BUTTON).is_empty());
    }

    #[test]
    fn scrolling_is_in_wheel_steps_of_120_with_down_positive() {
        let (mut pointer, log) = pointer();
        pointer.scroll(-1, 2).unwrap();
        let requests = log.requests();
        let scroll = requests
            .iter()
            .find(|request| request.is(POINTER_SCROLL, 2))
            .unwrap();
        let mut args = scroll.args();
        assert_eq!((args.int(), args.int()), (Some(-120), Some(240)));
    }

    #[test]
    fn a_press_that_failed_does_not_keep_its_device_emulating() {
        let mut removed = false;
        let (stream, log) = fake_server::serve_with(Setup::default(), move |request, _| {
            if removed && request.object == POINTER_BUTTON {
                return Reply::of(vec![fake_server::invalid_object(POINTER_BUTTON)]);
            }
            if !request.is(POINTER_DEVICE, 1) {
                return Reply::default();
            }
            removed = true;
            Reply::of(vec![fake_server::serial_event(POINTER_BUTTON, 0)])
        });
        let connection = Connection::open(stream, "letme-test").unwrap();
        let mut pointer = EiPointer::new(Arc::new(Mutex::new(connection)));
        pointer.button(Button::Left, Direction::Press).unwrap_err();
        pointer.move_by(1, 1).unwrap();
        assert_eq!(log.opcodes(POINTER_DEVICE).last(), Some(&2));
    }

    #[test]
    fn a_held_button_keeps_its_device_emulating() {
        let (mut pointer, log) = pointer();
        pointer.move_to(10, 10).unwrap();
        pointer.button(Button::Left, Direction::Press).unwrap();
        pointer.move_to(20, 20).unwrap();
        pointer.button(Button::Left, Direction::Release).unwrap();
        let opcodes = log.opcodes(ABSOLUTE_DEVICE);
        let emulation: Vec<u32> = opcodes.into_iter().filter(|&opcode| opcode != 4).collect();
        assert_eq!(emulation, [1, 3, 2, 1, 3, 3, 3, 2]);
        assert!(
            log.opcodes(POINTER_DEVICE)
                .iter()
                .all(|&opcode| opcode == 4)
        );
    }
}
