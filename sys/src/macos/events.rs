//! CoreGraphics events, posted where the keyboard and mouse post theirs.

use std::io;
use std::ptr;
use std::time::Duration;

use super::Object;
use super::cf::Owned;
use super::objc;

/// `kCGEventSourceStateHIDSystemState`: the events count as coming from the hardware.
const HID_SYSTEM_STATE: i32 = 1;
/// `kCGHIDEventTap`.
const HID_EVENT_TAP: u32 = 0;
/// `kCGScrollEventUnitLine`.
const LINES: u32 = 1;

// `CGEventType` values.
const MOUSE_MOVED: u32 = 5;
const LEFT_MOUSE_DOWN: u32 = 1;
const LEFT_MOUSE_UP: u32 = 2;
const LEFT_MOUSE_DRAGGED: u32 = 6;
const RIGHT_MOUSE_DOWN: u32 = 3;
const RIGHT_MOUSE_UP: u32 = 4;
const RIGHT_MOUSE_DRAGGED: u32 = 7;
const OTHER_MOUSE_DOWN: u32 = 25;
const OTHER_MOUSE_UP: u32 = 26;
const OTHER_MOUSE_DRAGGED: u32 = 27;

// `CGEventField` values.
const CLICK_STATE: u32 = 1;
const BUTTON_NUMBER: u32 = 3;

/// The key apps read as the key of a typed character. The character itself travels in the event.
const TEXT_KEYCODE: u16 = 0;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
struct Point {
    x: f64,
    y: f64,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Point>() == 16 && align_of::<Point>() == 8);

// CGEvent.h, CGEventSource.h, CGDirectDisplay.h
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    safe fn CGEventSourceCreate(state: i32) -> Object;
    safe fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventCreate(source: Object) -> Object;
    fn CGEventCreateKeyboardEvent(source: Object, keycode: u16, down: bool) -> Object;
    fn CGEventKeyboardSetUnicodeString(event: Object, length: usize, units: *const u16);
    fn CGEventSetFlags(event: Object, flags: u64);
    fn CGEventCreateMouseEvent(source: Object, kind: u32, position: Point, button: u32) -> Object;
    fn CGEventSetIntegerValueField(event: Object, field: u32, value: i64);
    fn CGEventCreateScrollWheelEvent(
        source: Object,
        units: u32,
        wheels: u32,
        vertical: i32,
        ...
    ) -> Object;
    fn CGEventGetLocation(event: Object) -> Point;
    fn CGEventPost(tap: u32, event: Object);
    fn CGGetDisplaysWithPoint(
        point: Point,
        capacity: u32,
        displays: *mut u32,
        count: *mut u32,
    ) -> i32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Direction {
    Press,
    Release,
}

/// Posts the virtual key `keycode` (`Events.h` in `HIToolbox`) going down or up, with exactly the
/// modifier `flags` (`CGEventFlags`) held.
pub fn post_key(keycode: u16, direction: Direction, flags: u64) -> io::Result<()> {
    post(&key_event(keycode, direction, flags)?);
    Ok(())
}

/// Posts a press and a release that type `character`, with no modifier held.
pub fn post_character(character: char) -> io::Result<()> {
    for direction in [Direction::Press, Direction::Release] {
        post(&character_event(character, direction)?);
    }
    Ok(())
}

/// Moves the pointer to `x`, `y`: points from the top-left corner of the main display. While a
/// button is held, `dragging` names it (as in [`post_button`]), and apps see a drag.
pub fn post_motion(x: f64, y: f64, dragging: Option<u32>) -> io::Result<()> {
    post(&motion_event(Point { x, y }, dragging)?);
    Ok(())
}

/// Posts mouse button `button` going down or up at `x`, `y`. Buttons count from 0: left, right,
/// middle, then the others. `clicks` is the click state apps read: 2 for both events of the second
/// click of a double click.
pub fn post_button(
    button: u32,
    direction: Direction,
    x: f64,
    y: f64,
    clicks: i64,
) -> io::Result<()> {
    post(&button_event(button, direction, Point { x, y }, clicks)?);
    Ok(())
}

/// Scrolls by whole lines. Positive `vertical` scrolls up and positive `horizontal` left.
pub fn post_scroll(vertical: i32, horizontal: i32) -> io::Result<()> {
    post(&scroll_event(vertical, horizontal)?);
    Ok(())
}

/// The `CGEventFlags` of the modifier keys held on the keyboards now, and of Caps Lock.
#[must_use]
pub fn modifier_flags() -> u64 {
    CGEventSourceFlagsState(HID_SYSTEM_STATE)
}

pub fn pointer_location() -> io::Result<(f64, f64)> {
    // SAFETY: a null source is allowed; the event is only read.
    let event = unsafe { CGEventCreate(ptr::null()) };
    // SAFETY: a Create function hands over the reference it returns.
    let event = unsafe { Owned::new(event) }.ok_or_else(no_event)?;
    // SAFETY: `event` is a live event.
    let point = unsafe { CGEventGetLocation(event.as_object()) };
    Ok((point.x, point.y))
}

/// The longest time from one press to the next that still makes a double click, as the user set
/// it.
pub fn double_click_interval() -> io::Result<Duration> {
    let seconds = objc::with_pool(|| {
        let class = objc::class(c"NSEvent")?;
        // SAFETY: `+ (NSTimeInterval)doubleClickInterval`, a `double`.
        Ok::<_, io::Error>(unsafe { objc::double(class, c"doubleClickInterval") })
    })?;
    Duration::try_from_secs_f64(seconds).map_err(io::Error::other)
}

#[must_use]
pub fn is_on_a_display(x: f64, y: f64) -> bool {
    let mut count = 0;
    // SAFETY: with a capacity of 0 and no display list, the call only writes the count.
    let error =
        unsafe { CGGetDisplaysWithPoint(Point { x, y }, 0, ptr::null_mut(), &raw mut count) };
    error == 0 && count > 0
}

fn source() -> io::Result<Owned> {
    // SAFETY: a Create function hands over the reference it returns.
    unsafe { Owned::new(CGEventSourceCreate(HID_SYSTEM_STATE)) }
        .ok_or_else(|| io::Error::other("cannot make an event source"))
}

fn key_event(keycode: u16, direction: Direction, flags: u64) -> io::Result<Owned> {
    let source = source()?;
    let down = direction == Direction::Press;
    // SAFETY: `source` is a live event source, and any key code is allowed.
    let event = unsafe { CGEventCreateKeyboardEvent(source.as_object(), keycode, down) };
    // SAFETY: a Create function hands over the reference it returns.
    let event = unsafe { Owned::new(event) }.ok_or_else(no_event)?;
    // SAFETY: `event` is a live event.
    unsafe { CGEventSetFlags(event.as_object(), flags) };
    Ok(event)
}

fn character_event(character: char, direction: Direction) -> io::Result<Owned> {
    let event = key_event(TEXT_KEYCODE, direction, 0)?;
    let mut buffer = [0; 2];
    let units = character.encode_utf16(&mut buffer);
    // SAFETY: `units` holds `units.len()` UTF-16 units, which the event copies.
    unsafe { CGEventKeyboardSetUnicodeString(event.as_object(), units.len(), units.as_ptr()) };
    Ok(event)
}

fn motion_event(point: Point, dragging: Option<u32>) -> io::Result<Owned> {
    let (kind, button) = match dragging {
        None => (MOUSE_MOVED, 0),
        Some(0) => (LEFT_MOUSE_DRAGGED, 0),
        Some(1) => (RIGHT_MOUSE_DRAGGED, 1),
        Some(other) => (OTHER_MOUSE_DRAGGED, other),
    };
    mouse_event(kind, point, button)
}

fn button_event(button: u32, direction: Direction, point: Point, clicks: i64) -> io::Result<Owned> {
    let kind = match (button, direction) {
        (0, Direction::Press) => LEFT_MOUSE_DOWN,
        (0, Direction::Release) => LEFT_MOUSE_UP,
        (1, Direction::Press) => RIGHT_MOUSE_DOWN,
        (1, Direction::Release) => RIGHT_MOUSE_UP,
        (_, Direction::Press) => OTHER_MOUSE_DOWN,
        (_, Direction::Release) => OTHER_MOUSE_UP,
    };
    let event = mouse_event(kind, point, button)?;
    // SAFETY: `event` is a live mouse event.
    unsafe { CGEventSetIntegerValueField(event.as_object(), CLICK_STATE, clicks) };
    Ok(event)
}

/// A mouse event of `kind`. The button number goes in its field too: `CGEventCreateMouseEvent`
/// reads its `button` argument for the "other" kinds only.
fn mouse_event(kind: u32, point: Point, button: u32) -> io::Result<Owned> {
    let source = source()?;
    // SAFETY: `source` is a live event source, and `kind` is a mouse event type.
    let event = unsafe { CGEventCreateMouseEvent(source.as_object(), kind, point, button) };
    // SAFETY: a Create function hands over the reference it returns.
    let event = unsafe { Owned::new(event) }.ok_or_else(no_event)?;
    // SAFETY: `event` is a live mouse event.
    unsafe { CGEventSetIntegerValueField(event.as_object(), BUTTON_NUMBER, i64::from(button)) };
    Ok(event)
}

fn scroll_event(vertical: i32, horizontal: i32) -> io::Result<Owned> {
    let source = source()?;
    // SAFETY: `source` is a live event source, and a count of two wheels reads one more
    // amount, an `int32_t`.
    let event = unsafe {
        CGEventCreateScrollWheelEvent(source.as_object(), LINES, 2, vertical, horizontal)
    };
    // SAFETY: a Create function hands over the reference it returns.
    unsafe { Owned::new(event) }.ok_or_else(no_event)
}

fn post(event: &Owned) {
    // SAFETY: `event` is a live event; posting copies what it needs.
    unsafe { CGEventPost(HID_EVENT_TAP, event.as_object()) };
}

fn no_event() -> io::Error {
    io::Error::other("CoreGraphics did not make the event")
}

#[cfg(test)]
mod tests {
    use super::*;

    // `CGEventField` values the tests read.
    const KEYCODE: u32 = 9;
    const SCROLL_VERTICAL: u32 = 11;
    const SCROLL_HORIZONTAL: u32 = 12;

    // CGEvent.h
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventGetType(event: Object) -> u32;
        fn CGEventGetFlags(event: Object) -> u64;
        fn CGEventGetIntegerValueField(event: Object, field: u32) -> i64;
        fn CGEventKeyboardGetUnicodeString(
            event: Object,
            capacity: usize,
            length: *mut usize,
            units: *mut u16,
        );
    }

    fn field(event: &Owned, field: u32) -> i64 {
        // SAFETY: `event` is a live event.
        unsafe { CGEventGetIntegerValueField(event.as_object(), field) }
    }

    fn kind(event: &Owned) -> u32 {
        // SAFETY: `event` is a live event.
        unsafe { CGEventGetType(event.as_object()) }
    }

    #[test]
    fn a_key_event_carries_its_keycode_and_exactly_the_flags_given() {
        let command_and_shift = 0x0010_0000 | 0x0002_0000;
        let event = key_event(0x09, Direction::Press, command_and_shift).unwrap();
        assert_eq!(field(&event, KEYCODE), 0x09);
        // SAFETY: `event` is a live event.
        let flags = unsafe { CGEventGetFlags(event.as_object()) };
        assert_eq!(flags, command_and_shift);
    }

    #[test]
    fn a_character_event_carries_both_halves_of_a_surrogate_pair() {
        let event = character_event('🎉', Direction::Press).unwrap();
        let mut units = [0; 4];
        let mut length = 0;
        let (object, capacity, buffer) = (event.as_object(), units.len(), units.as_mut_ptr());
        // SAFETY: `buffer` has room for `capacity` units, and `length` receives the count.
        unsafe { CGEventKeyboardGetUnicodeString(object, capacity, &raw mut length, buffer) };
        assert_eq!(&units[..length], [0xD83C, 0xDF89]);
        // SAFETY: `event` is a live event.
        let flags = unsafe { CGEventGetFlags(event.as_object()) };
        assert_eq!(flags, 0);
    }

    #[test]
    fn buttons_past_the_right_one_are_other_buttons_with_their_number() {
        let point = Point { x: 10.0, y: 20.0 };
        let left = button_event(0, Direction::Press, point, 1).unwrap();
        let back = button_event(3, Direction::Release, point, 1).unwrap();
        assert_eq!(kind(&left), LEFT_MOUSE_DOWN);
        assert_eq!(
            (kind(&back), field(&back, BUTTON_NUMBER)),
            (OTHER_MOUSE_UP, 3)
        );
        // SAFETY: `left` is a live event.
        let location = unsafe { CGEventGetLocation(left.as_object()) };
        assert_eq!(location, point);
    }

    #[test]
    fn a_button_event_carries_the_click_state_it_is_given() {
        let point = Point { x: 1.0, y: 2.0 };
        let single = button_event(0, Direction::Press, point, 1).unwrap();
        let double = button_event(0, Direction::Release, point, 2).unwrap();
        assert_eq!(field(&single, CLICK_STATE), 1);
        assert_eq!(field(&double, CLICK_STATE), 2);
    }

    #[test]
    fn motion_with_a_button_held_is_a_drag() {
        let point = Point { x: 1.0, y: 2.0 };
        assert_eq!(kind(&motion_event(point, None).unwrap()), MOUSE_MOVED);
        assert_eq!(
            kind(&motion_event(point, Some(1)).unwrap()),
            RIGHT_MOUSE_DRAGGED
        );
    }

    #[test]
    fn a_scroll_event_carries_both_wheels() {
        let event = scroll_event(-2, 1).unwrap();
        assert_eq!(field(&event, SCROLL_VERTICAL), -2);
        assert_eq!(field(&event, SCROLL_HORIZONTAL), 1);
    }
}
