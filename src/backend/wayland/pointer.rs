use super::connection::{Event, unreadable};
use super::{Connection, Shared, lock};
use crate::backend::{Direction, Pointer};
use crate::proto::wayland::input::{self, Axis, State};
use crate::proto::wayland::{interface, output};
use crate::{Button, Error, ProtocolError, Result};

/// The pointer through `zwlr_virtual_pointer_v1`. Positions are in logical pixels over the
/// layout of every output, as `xdg_output` reports it.
pub(crate) struct WaylandPointer {
    connection: Shared,
    pointer: u32,
    outputs: Outputs,
}

/// The `wl_output`s bound so far, by global name, and the manager that tells where each sits.
struct Outputs {
    xdg_manager: Option<u32>,
    bound: Vec<(u32, u32)>,
}

/// An output's position and size.
type OutputBox = ((i32, i32), (i32, i32));

/// The box around every output, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl WaylandPointer {
    pub(crate) fn new(
        connection: Shared,
        manager: u32,
        seat: u32,
        xdg_manager: Option<u32>,
    ) -> Result<Self> {
        let pointer = {
            let mut connection = lock(&connection);
            let pointer = connection.new_id();
            connection.send(input::create_virtual_pointer(manager, seat, pointer))?;
            pointer
        };
        let outputs = Outputs {
            xdg_manager,
            bound: Vec::new(),
        };
        Ok(Self {
            connection,
            pointer,
            outputs,
        })
    }
}

impl Pointer for WaylandPointer {
    fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        let outputs = {
            let mut connection = lock(&self.connection);
            self.outputs.boxes(&mut connection)?
        };
        let offset = |point: i32, start: i32| {
            point
                .checked_sub(start)
                .and_then(|offset| u32::try_from(offset).ok())
        };
        let on_an_output = outputs.iter().any(|&output| contains(output, x, y));
        let Some(layout) = bounding_box(outputs).filter(|_| on_an_output) else {
            return Err(Error::OutOfRange { x, y });
        };
        let (Some(left), Some(top)) = (offset(x, layout.x), offset(y, layout.y)) else {
            return Err(Error::OutOfRange { x, y });
        };
        let size = (layout.width, layout.height);
        let time = letme_sys::monotonic_millis();
        self.frame([input::motion_absolute(
            self.pointer,
            time,
            (left, top),
            size,
        )])
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        let time = letme_sys::monotonic_millis();
        self.frame([input::motion(self.pointer, time, dx, dy)])
    }

    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        let state = match direction {
            Direction::Press => State::Pressed,
            Direction::Release => State::Released,
        };
        let time = letme_sys::monotonic_millis();
        self.frame([input::button(self.pointer, time, evdev_code(button), state)])
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let time = letme_sys::monotonic_millis();
        let mut events = vec![input::axis_source_wheel(self.pointer)];
        for (steps, axis) in [(dy, Axis::Vertical), (dx, Axis::Horizontal)] {
            if steps != 0 {
                events.push(input::axis_discrete(self.pointer, time, axis, steps));
            }
        }
        self.frame(events)
    }
}

impl WaylandPointer {
    fn frame(&self, events: impl IntoIterator<Item = Option<Vec<u8>>>) -> Result<()> {
        let mut connection = lock(&self.connection);
        for event in events {
            connection.send(event)?;
        }
        connection.send(input::frame(self.pointer))?;
        connection.roundtrip().map(drop)
    }
}

impl Outputs {
    /// Asks each output where it sits now: outputs come and go, move, and change size with their
    /// scale.
    fn boxes(&mut self, connection: &mut Connection) -> Result<Vec<OutputBox>> {
        let manager = self.xdg_manager.ok_or_else(|| {
            Error::Protocol(ProtocolError::new(
                "the compositor offers no zxdg_output_manager_v1, which tells where outputs are",
            ))
        })?;
        connection.roundtrip()?;
        self.bind_new(connection)?;
        let mut described = Vec::new();
        for &(_, output) in &self.bound {
            let id = connection.new_id();
            connection.send(output::get_xdg_output(manager, id, output))?;
            described.push(id);
        }
        let events = connection.roundtrip()?;
        for &id in &described {
            connection.send(output::destroy(id))?;
        }
        let mut boxes = Vec::new();
        for &id in &described {
            boxes.extend(output_box(&events, id)?);
        }
        Ok(boxes)
    }

    /// Forgets the outputs the compositor removed and binds the ones it added.
    fn bind_new(&mut self, connection: &mut Connection) -> Result<()> {
        let offered = connection.globals(interface::OUTPUT);
        self.bound.retain(|(name, _)| offered.contains(name));
        for name in offered {
            if self.bound.iter().all(|&(known, _)| known != name) {
                let output = connection.bind_global(name, interface::OUTPUT)?;
                self.bound.push((name, output));
            }
        }
        Ok(())
    }
}

fn output_box(events: &[Event], id: u32) -> Result<Option<OutputBox>> {
    let (mut position, mut size) = (None, None);
    for event in events.iter().filter(|event| event.object == id) {
        match output::event(&event.bytes).ok_or_else(unreadable)? {
            output::Event::Position { x, y } => position = Some((x, y)),
            output::Event::Size { width, height } => size = Some((width, height)),
            output::Event::Other => {}
        }
    }
    Ok(position.zip(size))
}

fn contains(((left, top), (width, height)): OutputBox, x: i32, y: i32) -> bool {
    let within = |start: i32, size: i32, point: i32| {
        point
            .checked_sub(start)
            .is_some_and(|offset| (0..size).contains(&offset))
    };
    within(left, width, x) && within(top, height, y)
}

/// `None` without an output of some size.
fn bounding_box(outputs: impl IntoIterator<Item = OutputBox>) -> Option<Layout> {
    let mut edges: Option<(i64, i64, i64, i64)> = None;
    for ((x, y), (width, height)) in outputs {
        if width <= 0 || height <= 0 {
            continue;
        }
        let (left, top) = (i64::from(x), i64::from(y));
        let (right, bottom) = (
            left.checked_add(width.into())?,
            top.checked_add(height.into())?,
        );
        edges = Some(match edges {
            None => (left, top, right, bottom),
            Some((l, t, r, b)) => (l.min(left), t.min(top), r.max(right), b.max(bottom)),
        });
    }
    let (left, top, right, bottom) = edges?;
    Some(Layout {
        x: i32::try_from(left).ok()?,
        y: i32::try_from(top).ok()?,
        width: u32::try_from(right.checked_sub(left)?).ok()?,
        height: u32::try_from(bottom.checked_sub(top)?).ok()?,
    })
}

/// The Linux input codes `BTN_LEFT` to `BTN_EXTRA`.
fn evdev_code(button: Button) -> u32 {
    match button {
        Button::Left => 0x110,
        Button::Right => 0x111,
        Button::Middle => 0x112,
        Button::Back => 0x113,
        Button::Forward => 0x114,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, Log, Request, message};
    use super::*;

    const REGISTRY: u32 = 2;
    const MANAGER: u32 = 20;
    const XDG_MANAGER: u32 = 21;
    const SEAT: u32 = 22;

    /// Output 10 is 1024 by 768 at the origin. Output 11, 800 by 600 to its right, appears with
    /// the first pointer frame.
    fn answer() -> impl FnMut(&Request, &Log) -> Vec<Vec<u8>> {
        let mut outputs: Vec<(u32, u32)> = Vec::new();
        let mut plugged = false;
        move |request, _| {
            let mut events = fake_server::globals(request, &[(10, interface::OUTPUT)]);
            outputs.extend(fake_server::bound(request, REGISTRY));
            if request.object == XDG_MANAGER && request.opcode == 1 {
                let (id, output) = (request.word(0), request.word(1));
                let name = outputs
                    .iter()
                    .find(|&&(_, known)| known == output)
                    .unwrap()
                    .0;
                events.extend(describe(id, name));
            }
            if request.opcode == 4 && !plugged {
                plugged = true;
                events.extend(fake_server::globals_of(
                    REGISTRY,
                    &[(11, interface::OUTPUT)],
                ));
            }
            events
        }
    }

    /// The position and size events of output `name`, for the `xdg_output` `id`.
    fn describe(id: u32, name: u32) -> [Vec<u8>; 2] {
        let (x, width, height) = if name == 10 {
            (0, 1024, 768)
        } else {
            (1024, 800, 600)
        };
        let position = message(id, 0, |args| {
            args.int(x).int(0);
        });
        let size = message(id, 1, |args| {
            args.int(width).int(height);
        });
        [position, size]
    }

    fn pointer(xdg_manager: Option<u32>) -> (WaylandPointer, Log) {
        let (mut connection, log) = fake_server::serve_with(answer());
        connection.read_registry().unwrap();
        let shared = Arc::new(Mutex::new(connection));
        (
            WaylandPointer::new(shared, MANAGER, SEAT, xdg_manager).unwrap(),
            log,
        )
    }

    /// The position and layout size of each absolute motion.
    fn motions(log: &Log, pointer: u32) -> Vec<[u32; 4]> {
        log.requests()
            .iter()
            .filter(|request| request.object == pointer && request.opcode == 1)
            .map(|request| [1, 2, 3, 4].map(|index| request.word(index)))
            .collect()
    }

    #[test]
    fn a_move_is_a_fraction_of_the_layout_and_an_output_plugged_in_later_joins_it() {
        let (mut pointer, log) = pointer(Some(XDG_MANAGER));
        pointer.move_to(100, 50).unwrap();
        pointer.move_to(1500, 10).unwrap();
        let moved = motions(&log, pointer.pointer);
        assert_eq!(moved, [[100, 50, 1024, 768], [1500, 10, 1824, 768]]);
    }

    #[test]
    fn a_position_outside_every_output_is_out_of_range() {
        let (mut pointer, _log) = pointer(Some(XDG_MANAGER));
        let result = pointer.move_to(-1, 0);
        assert!(matches!(result, Err(Error::OutOfRange { x: -1, y: 0 })));
    }

    #[test]
    fn a_position_between_outputs_is_out_of_range() {
        let (mut pointer, _log) = pointer(Some(XDG_MANAGER));
        pointer.move_to(100, 50).unwrap();
        let result = pointer.move_to(1500, 700);
        assert!(
            matches!(result, Err(Error::OutOfRange { x: 1500, y: 700 })),
            "{result:?}"
        );
    }

    #[test]
    fn without_xdg_output_a_move_fails_but_a_click_works() {
        let (mut pointer, _log) = pointer(None);
        assert!(matches!(pointer.move_to(0, 0), Err(Error::Protocol(_))));
        pointer.button(Button::Left, Direction::Press).unwrap();
    }

    #[test]
    fn the_layout_spans_every_output() {
        let outputs = [((0, 0), (1920, 1080)), ((1920, -200), (1280, 1024))];
        let layout = bounding_box(outputs).unwrap();
        assert_eq!(
            layout,
            Layout {
                x: 0,
                y: -200,
                width: 3200,
                height: 1280
            }
        );
    }

    #[test]
    fn an_output_without_a_size_is_left_out() {
        let outputs = [((0, 0), (0, 0)), ((100, 0), (800, 600))];
        let layout = bounding_box(outputs).unwrap();
        assert_eq!((layout.x, layout.width), (100, 800));
        assert_eq!(bounding_box([((0, 0), (0, 0))]), None);
    }
}
