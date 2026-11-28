//! Input through `SendInput`: keys, characters as UTF-16 units, pointer motion, buttons and the
//! wheel.

use std::ffi::c_void;
use std::{io, iter, ptr};

use super::failed;

// WinUser.h
const INPUT_MOUSE: u32 = 0;
const INPUT_KEYBOARD: u32 = 1;
const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
const KEYEVENTF_KEYUP: u32 = 0x0002;
const KEYEVENTF_UNICODE: u32 = 0x0004;
const MOUSEEVENTF_MOVE: u32 = 0x0001;
const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
const MOUSEEVENTF_XDOWN: u32 = 0x0080;
const MOUSEEVENTF_XUP: u32 = 0x0100;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const MOUSEEVENTF_HWHEEL: u32 = 0x1000;
const MOUSEEVENTF_VIRTUALDESK: u32 = 0x4000;
const MOUSEEVENTF_ABSOLUTE: u32 = 0x8000;
const XBUTTON1: u32 = 1;
const XBUTTON2: u32 = 2;
const WHEEL_DELTA: i32 = 120;
const MONITOR_DEFAULTTONULL: u32 = 0;

// windef.h
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE: isize = -3;
const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;

/// The span of absolute pointer positions: 65536 steps across the virtual screen.
const ABSOLUTE_SPAN: i64 = 1 << 16;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyboardInput {
    code: u16,
    scan: u16,
    flags: u32,
    time: u32,
    extra: usize,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MouseInput {
    dx: i32,
    dy: i32,
    data: u32,
    flags: u32,
    time: u32,
    extra: usize,
}

/// `HARDWAREINPUT`, the third member, is smaller than both and never sent.
#[repr(C)]
#[derive(Clone, Copy)]
union Event {
    keyboard: KeyboardInput,
    mouse: MouseInput,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Input {
    kind: u32,
    event: Event,
}

/// `INPUT`'s size, which `SendInput` checks.
#[cfg(target_pointer_width = "64")]
const INPUT_SIZE: i32 = 40;
#[cfg(target_pointer_width = "32")]
const INPUT_SIZE: i32 = 28;

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Input>() == 40 && align_of::<Input>() == 8);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(size_of::<Input>() == 28 && align_of::<Input>() == 4);

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Point {
    pub(super) x: i32,
    pub(super) y: i32,
}

const _: () = assert!(size_of::<Point>() == 8 && align_of::<Point>() == 4);

/// A `RECT`. `right` and `bottom` lie just past it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

const _: () = assert!(size_of::<Rect>() == 16 && align_of::<Rect>() == 4);

/// `MONITORENUMPROC`. Its `LPARAM` is a pointer here, which has the same size.
type MonitorEnumProc = unsafe extern "system" fn(isize, isize, *mut Rect, *mut c_void) -> i32;

// WinUser.h
#[link(name = "user32")]
unsafe extern "system" {
    fn SendInput(count: u32, inputs: *const Input, size: i32) -> u32;
    fn GetCursorPos(point: *mut Point) -> i32;
    safe fn MonitorFromPoint(point: Point, flags: u32) -> isize;
    fn EnumDisplayMonitors(
        device: isize,
        clip: *const Rect,
        callback: MonitorEnumProc,
        bounds: *mut c_void,
    ) -> i32;
    safe fn SetThreadDpiAwarenessContext(context: isize) -> isize;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Direction {
    Press,
    Release,
}

/// What one key event carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stroke {
    /// A virtual key, and the scan code apps read beside it. Extended keys have the `0xE0` scan
    /// code prefix: the arrows and the six keys above them, the right Ctrl and Alt, the Windows
    /// keys.
    Virtual {
        code: u16,
        scan: u16,
        extended: bool,
    },
    /// One UTF-16 unit, which apps receive as a typed character (`VK_PACKET`). A character
    /// outside the Basic Multilingual Plane takes two: its surrogate pair, high first.
    Unicode(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    /// `XBUTTON1`.
    Back,
    /// `XBUTTON2`.
    Forward,
}

/// One notch of a wheel, turned in this direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Wheel {
    Up,
    Down,
    Left,
    Right,
}

/// Sends the key events in order, in one call, so that no other input comes between them.
pub fn send_keys(events: &[(Stroke, Direction)]) -> io::Result<()> {
    let inputs: Vec<Input> = events
        .iter()
        .map(|&(stroke, direction)| Input::keyboard(key(stroke, direction)))
        .collect();
    send(&inputs)
}

/// Moves the pointer to `x`, `y`: physical pixels on the virtual screen, whose origin is the top
/// left corner of the primary monitor. The move is absolute, so pointer acceleration does not
/// apply.
pub fn move_pointer(x: i32, y: i32) -> io::Result<()> {
    let _pixels = PhysicalPixels::new();
    let (dx, dy) = normalized(x, y, &virtual_screen()?).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the position lies outside the virtual screen",
        )
    })?;
    let flags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    send(&[Input::mouse(mouse(dx, dy, 0, flags))])
}

/// Presses or releases `button` where the pointer is.
pub fn send_button(button: MouseButton, direction: Direction) -> io::Result<()> {
    send(&[Input::mouse(button_event(button, direction))])
}

/// Turns each wheel its count of notches (`WHEEL_DELTA` each) where the pointer is, in order and in
/// one call, so that no other input comes between them.
pub fn send_wheel(turns: &[(Wheel, u32)]) -> io::Result<()> {
    let mut inputs = Vec::new();
    for &(notch, count) in turns {
        let count = usize::try_from(count).unwrap_or(usize::MAX);
        inputs
            .try_reserve(count)
            .map_err(|_too_many| io::Error::from(io::ErrorKind::OutOfMemory))?;
        inputs.extend(iter::repeat_n(Input::mouse(wheel_event(notch)), count));
    }
    send(&inputs)
}

/// The pointer position in physical pixels on the virtual screen.
pub fn cursor_position() -> io::Result<(i32, i32)> {
    let _pixels = PhysicalPixels::new();
    let mut point = Point::default();
    // SAFETY: `point` is the `POINT` the call writes.
    if unsafe { GetCursorPos(&raw mut point) } == 0 {
        return Err(failed("GetCursorPos"));
    }
    Ok((point.x, point.y))
}

/// Whether a monitor shows the pixel `x`, `y` of the virtual screen. The virtual screen is the
/// rectangle around every monitor, so it can hold points that none shows.
#[must_use]
pub fn is_on_a_monitor(x: i32, y: i32) -> bool {
    let _pixels = PhysicalPixels::new();
    MonitorFromPoint(Point { x, y }, MONITOR_DEFAULTTONULL) != 0
}

impl Input {
    fn keyboard(keyboard: KeyboardInput) -> Self {
        Self {
            kind: INPUT_KEYBOARD,
            event: Event { keyboard },
        }
    }

    fn mouse(mouse: MouseInput) -> Self {
        Self {
            kind: INPUT_MOUSE,
            event: Event { mouse },
        }
    }
}

fn send(inputs: &[Input]) -> io::Result<()> {
    let count = u32::try_from(inputs.len()).map_err(|_too_many| {
        io::Error::new(io::ErrorKind::InvalidInput, "too many events for one call")
    })?;
    // SAFETY: `inputs` holds `count` `INPUT` structures of `INPUT_SIZE` bytes, which the call
    // only reads.
    let inserted = unsafe { SendInput(count, inputs.as_ptr(), INPUT_SIZE) };
    if inserted == count {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(0) {
        return Err(io::Error::other(format!(
            "Windows took {inserted} of {count} input events"
        )));
    }
    Err(error)
}

fn key(stroke: Stroke, direction: Direction) -> KeyboardInput {
    let (code, scan, kind) = match stroke {
        Stroke::Virtual {
            code,
            scan,
            extended,
        } => (code, scan, if extended { KEYEVENTF_EXTENDEDKEY } else { 0 }),
        Stroke::Unicode(unit) => (0, unit, KEYEVENTF_UNICODE),
    };
    let up = match direction {
        Direction::Press => 0,
        Direction::Release => KEYEVENTF_KEYUP,
    };
    KeyboardInput {
        code,
        scan,
        flags: kind | up,
        time: 0,
        extra: 0,
    }
}

fn mouse(dx: i32, dy: i32, data: u32, flags: u32) -> MouseInput {
    MouseInput {
        dx,
        dy,
        data,
        flags,
        time: 0,
        extra: 0,
    }
}

fn button_event(button: MouseButton, direction: Direction) -> MouseInput {
    let (press, release, data) = match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
        MouseButton::Back => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON1),
        MouseButton::Forward => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, XBUTTON2),
    };
    let flags = match direction {
        Direction::Press => press,
        Direction::Release => release,
    };
    mouse(0, 0, data, flags)
}

/// The vertical wheel counts away from the user as positive, the horizontal one right.
fn wheel_event(notch: Wheel) -> MouseInput {
    let (flags, delta) = match notch {
        Wheel::Up => (MOUSEEVENTF_WHEEL, WHEEL_DELTA),
        Wheel::Down => (MOUSEEVENTF_WHEEL, -WHEEL_DELTA),
        Wheel::Left => (MOUSEEVENTF_HWHEEL, -WHEEL_DELTA),
        Wheel::Right => (MOUSEEVENTF_HWHEEL, WHEEL_DELTA),
    };
    mouse(0, 0, u32::from_ne_bytes(delta.to_ne_bytes()), flags)
}

/// The virtual screen, the rectangle around every monitor, in the units of the calling thread's
/// DPI awareness. `GetSystemMetrics` is not DPI aware, by Microsoft's docs, so it may answer in
/// other units.
fn virtual_screen() -> io::Result<Rect> {
    let mut bounds: Option<Rect> = None;
    // SAFETY: `take_in` runs only during the call, each time with the pointer to `bounds`, which
    // outlives the call and is not touched meanwhile.
    let listed = unsafe { EnumDisplayMonitors(0, ptr::null(), take_in, (&raw mut bounds).cast()) };
    if listed == 0 {
        return Err(failed("EnumDisplayMonitors"));
    }
    bounds.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Windows lists no monitor"))
}

/// Widens the `Option<Rect>` at `bounds` to take in `monitor`.
unsafe extern "system" fn take_in(
    _monitor: isize,
    _device: isize,
    monitor: *mut Rect,
    bounds: *mut c_void,
) -> i32 {
    // SAFETY: Windows passes the monitor's rectangle, valid during the call.
    let Some(&monitor) = (unsafe { monitor.as_ref() }) else {
        return 1;
    };
    // SAFETY: `virtual_screen` passes a pointer to its `Option<Rect>`, which outlives the
    // enumeration, and nothing else uses it meanwhile.
    let bounds = unsafe { &mut *bounds.cast::<Option<Rect>>() };
    *bounds = Some(bounds.map_or(monitor, |bounds| around(bounds, monitor)));
    1
}

fn around(one: Rect, other: Rect) -> Rect {
    Rect {
        left: one.left.min(other.left),
        top: one.top.min(other.top),
        right: one.right.max(other.right),
        bottom: one.bottom.max(other.bottom),
    }
}

/// The absolute position `SendInput` takes for the pixel `x`, `y`: 0 to 65535 across `screen`.
/// It aims at the middle of the pixel, so that Windows, which scales it back down and rounds, lands
/// on that pixel.
fn normalized(x: i32, y: i32, screen: &Rect) -> Option<(i32, i32)> {
    let dx = normalized_axis(x, screen.left, screen.right)?;
    let dy = normalized_axis(y, screen.top, screen.bottom)?;
    Some((dx, dy))
}

fn normalized_axis(position: i32, start: i32, end: i32) -> Option<i32> {
    let offset = i64::from(position) - i64::from(start);
    let length = i64::from(end) - i64::from(start);
    if offset < 0 || offset >= length {
        return None;
    }
    i32::try_from((2 * offset + 1) * ABSOLUTE_SPAN / (2 * length)).ok()
}

/// Makes the calling thread see physical pixels on every monitor until dropped, whatever DPI
/// awareness the program declared, then puts the thread's own back. Without it, Windows scales
/// the positions and sizes that a program unaware of DPI sees.
pub(super) struct PhysicalPixels {
    previous: isize,
}

impl PhysicalPixels {
    pub(super) fn new() -> Self {
        let mut previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if previous == 0 {
            previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE);
        }
        Self { previous }
    }
}

impl Drop for PhysicalPixels {
    fn drop(&mut self) {
        if self.previous != 0 {
            SetThreadDpiAwarenessContext(self.previous);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_HD: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    /// What Windows does with an absolute position: scales it to the screen and rounds down.
    fn pixel(normalized: i32, start: i32, length: i32) -> i32 {
        let scaled = i64::from(normalized) * i64::from(length) / ABSOLUTE_SPAN;
        start + i32::try_from(scaled).unwrap()
    }

    #[test]
    fn every_pixel_normalizes_to_a_position_that_lands_on_it() {
        for x in [0, 1, 959, 960, 1918, 1919] {
            let (dx, _) = normalized(x, 0, &FULL_HD).unwrap();
            assert!((0..=65535).contains(&dx), "{x} gave {dx}");
            assert_eq!(pixel(dx, 0, 1920), x);
        }
    }

    #[test]
    fn a_monitor_left_of_and_above_the_primary_has_negative_pixels() {
        let left_monitor = Rect {
            left: -1280,
            top: -200,
            right: 0,
            bottom: 824,
        };
        let screen = around(FULL_HD, left_monitor);
        let expected = Rect {
            left: -1280,
            top: -200,
            right: 1920,
            bottom: 1080,
        };
        assert_eq!(screen, expected);
        let (left, top) = normalized(-1280, -200, &screen).unwrap();
        assert_eq!(
            (pixel(left, -1280, 3200), pixel(top, -200, 1280)),
            (-1280, -200)
        );
        let (beside, level) = normalized(-1, 0, &screen).unwrap();
        assert_eq!(
            (pixel(beside, -1280, 3200), pixel(level, -200, 1280)),
            (-1, 0)
        );
    }

    #[test]
    fn a_pixel_outside_the_virtual_screen_has_no_position() {
        assert_eq!(normalized(1920, 0, &FULL_HD), None);
        assert_eq!(normalized(0, -1, &FULL_HD), None);
        let empty = Rect {
            right: 0,
            ..FULL_HD
        };
        assert_eq!(normalized(0, 0, &empty), None);
    }

    #[test]
    fn a_unicode_stroke_carries_its_unit_as_the_scan_code() {
        let up = key(Stroke::Unicode(0xD83C), Direction::Release);
        assert_eq!(
            (up.code, up.scan, up.flags),
            (0, 0xD83C, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)
        );
    }

    #[test]
    fn a_virtual_key_carries_its_scan_code_and_the_extended_flag() {
        let left = Stroke::Virtual {
            code: 0x25,
            scan: 0x4B,
            extended: true,
        };
        let down = key(left, Direction::Press);
        assert_eq!(
            (down.code, down.scan, down.flags),
            (0x25, 0x4B, KEYEVENTF_EXTENDEDKEY)
        );
        let a = Stroke::Virtual {
            code: 0x41,
            scan: 0x1E,
            extended: false,
        };
        assert_eq!(key(a, Direction::Release).flags, KEYEVENTF_KEYUP);
    }

    #[test]
    fn back_and_forward_are_the_x_buttons() {
        let back = button_event(MouseButton::Back, Direction::Press);
        assert_eq!((back.flags, back.data), (MOUSEEVENTF_XDOWN, XBUTTON1));
        let forward = button_event(MouseButton::Forward, Direction::Release);
        assert_eq!((forward.flags, forward.data), (MOUSEEVENTF_XUP, XBUTTON2));
    }

    #[test]
    fn a_notch_down_is_a_negative_wheel_delta_and_one_right_a_positive_one() {
        let down = wheel_event(Wheel::Down);
        let delta = i32::from_ne_bytes(down.data.to_ne_bytes());
        assert_eq!((down.flags, delta), (MOUSEEVENTF_WHEEL, -120));
        let right = wheel_event(Wheel::Right);
        assert_eq!((right.flags, right.data), (MOUSEEVENTF_HWHEEL, 120));
    }

    #[test]
    #[ignore = "needs a desktop: lists the monitors"]
    fn the_virtual_screen_holds_the_pointer() {
        let _pixels = PhysicalPixels::new();
        let screen = virtual_screen().unwrap();
        let (x, y) = cursor_position().unwrap();
        assert!(
            normalized(x, y, &screen).is_some(),
            "{x}, {y} in {screen:?}"
        );
    }

    #[test]
    #[ignore = "needs a desktop: moves the pointer"]
    fn the_pointer_lands_on_the_pixel_it_was_moved_to() {
        move_pointer(10, 20).unwrap();
        assert_eq!(cursor_position().unwrap(), (10, 20));
        move_pointer(1, 1).unwrap();
        assert_eq!(cursor_position().unwrap(), (1, 1));
    }
}
