//! Keys, buttons and the wheel through `/dev/uinput`, for a desktop that offers no other way, and
//! only when the user opts in. To the kernel a uinput device is a keyboard and a mouse: its keys
//! reach whatever has the focus, through a layout `letme` cannot read. So it sends the keys of a
//! US keyboard, or of the keymap the caller names as the desktop's, and refuses any other
//! character rather than typing a wrong one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;

use letme_sys::UinputDevice;

use super::{Backends, Direction, Keyboard, Pointer, timing};
use crate::proto::evdev::{
    self, KEY, KEY_LEFTSHIFT, REL_HWHEEL, REL_WHEEL, REL_X, REL_Y, RELATIVE,
};
use crate::proto::keysym;
use crate::proto::xkb::{CompiledKeymap, Keymap, Stroke, modifier_keysyms};
use crate::{Button, Error, Key, Operation, Permission, Result};

pub(crate) const DEVICE: &str = "/dev/uinput";

/// Each device is made when it sends its first event. The keys are those of `keymap_file`, an
/// XKB keymap, or else of a US keyboard.
pub(crate) fn backends(
    path: &Path,
    app_name: &str,
    keymap_file: Option<&Path>,
) -> Result<Backends> {
    let layout = match keymap_file {
        Some(file) => Layout::Compiled(read_keymap(file)?),
        None => Layout::Us(Keymap::us()),
    };
    let (keyboard, pointer) = devices(path, app_name, &layout);
    Ok(Backends {
        keyboard: Some(Box::new(UinputKeyboard::new(keyboard, layout))),
        pointer: Some(Box::new(UinputPointer::new(pointer))),
        ..Backends::default()
    })
}

fn read_keymap(file: &Path) -> Result<CompiledKeymap> {
    let unreadable = |cause| Error::Keymap {
        file: file.to_owned(),
        cause,
    };
    let text = fs::read_to_string(file).map_err(|error| unreadable(Some(error)))?;
    CompiledKeymap::parse(&text).ok_or_else(|| unreadable(None))
}

/// The keyboard, with a key for each key of `layout`, and the pointer.
fn devices(path: &Path, app_name: &str, layout: &Layout) -> (Device, Device) {
    let keys = layout
        .codes()
        .into_iter()
        .filter_map(|code| u16::try_from(code).ok())
        .collect();
    let keyboard = Device::new(path, format!("{app_name} keyboard"), keys, Vec::new());
    let pointer = Device::new(
        path,
        format!("{app_name} pointer"),
        evdev::BUTTONS.to_vec(),
        vec![REL_X, REL_Y, REL_HWHEEL, REL_WHEEL],
    );
    (keyboard, pointer)
}

/// The keys the device types with: the first group of a keymap the caller gave, with Caps Lock
/// off, since the device cannot read the desktop's state.
enum Layout {
    Us(Keymap),
    Compiled(CompiledKeymap),
}

impl Layout {
    fn codes(&self) -> Vec<u32> {
        match self {
            Self::Us(us) => us.codes().collect(),
            Self::Compiled(keymap) => keymap.codes().collect(),
        }
    }

    /// The keys [`Keyboard::key`] presses for `key`. A shortcut's letter the first group lacks
    /// comes from another group, as apps match it in every group.
    fn key_keys(&self, key: Key) -> Option<Keys> {
        let keysyms: Vec<u32> = keysym::keysyms(key).collect();
        let keymap = match self {
            Self::Us(us) => return us_keys(us, &keysyms),
            Self::Compiled(keymap) => keymap,
        };
        let stroke = match key {
            Key::Modifier(_) => Stroke {
                code: keymap.modifier_key(modifier_keysyms(keysym::keysym(key)), 0)?,
                modifiers: Vec::new(),
            },
            Key::Char(_) | Key::Named(_) => keymap
                .stroke(&keysyms, 0, 0)
                .or_else(|| keymap.stroke_in_other_groups(&keysyms, 0, 0))?,
        };
        Keys::of(stroke)
    }

    /// The keys that type `char` in the first group.
    fn char_keys(&self, char: char) -> Option<Keys> {
        let keysyms: Vec<u32> = keysym::char_keysyms(char).collect();
        match self {
            Self::Us(us) => us_keys(us, &keysyms),
            Self::Compiled(keymap) => Keys::of(keymap.stroke(&keysyms, 0, 0)?),
        }
    }
}

/// A key and the modifier keys its level needs, as evdev codes.
#[derive(Debug, PartialEq, Eq)]
struct Keys {
    code: u16,
    modifiers: Vec<u16>,
}

impl Keys {
    /// `None` for a code past what a device can have.
    fn of(stroke: Stroke) -> Option<Self> {
        let modifiers = stroke
            .modifiers
            .into_iter()
            .map(|code| u16::try_from(code).ok());
        Some(Self {
            code: u16::try_from(stroke.code).ok()?,
            modifiers: modifiers.collect::<Option<_>>()?,
        })
    }
}

/// A US keyboard's key for one of `keysyms`, with Shift for its second level.
fn us_keys(us: &Keymap, keysyms: &[u32]) -> Option<Keys> {
    let (code, shift) = keysyms.iter().find_map(|&keysym| us.key(keysym))?;
    Some(Keys {
        code: u16::try_from(code).ok()?,
        modifiers: if shift {
            vec![KEY_LEFTSHIFT]
        } else {
            Vec::new()
        },
    })
}

/// An evdev type, code and value.
type Event = (u16, u16, i32);

/// Where the events go: a uinput device, or a list in tests.
trait Events: Send {
    fn send(&mut self, events: &[Event]) -> Result<()>;
}

struct Device {
    path: PathBuf,
    name: String,
    keys: Vec<u16>,
    /// `REL_X` and `REL_Y` make udev call the device a mouse, though `letme` moves neither.
    axes: Vec<u16>,
    open: Option<UinputDevice>,
}

impl Device {
    fn new(path: &Path, name: String, keys: Vec<u16>, axes: Vec<u16>) -> Self {
        Self {
            path: path.to_owned(),
            name,
            keys,
            axes,
            open: None,
        }
    }

    fn create(&self) -> Result<UinputDevice> {
        let device = UinputDevice::create(&self.path, &self.name, &self.keys, &self.axes)
            .map_err(not_created)?;
        thread::sleep(timing::UINPUT_SETTLE);
        Ok(device)
    }
}

impl Events for Device {
    fn send(&mut self, events: &[Event]) -> Result<()> {
        let device = match self.open.take() {
            Some(device) => device,
            None => self.create()?,
        };
        self.open
            .insert(device)
            .send(events)
            .map_err(Error::Disconnected)
    }
}

fn not_created(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::PermissionDenied {
        Error::NotPermitted(Permission::Uinput)
    } else {
        Error::Connect(error)
    }
}

/// Each call that leaves no key held waits [`timing::UINPUT_DRAIN`] before it returns.
struct UinputKeyboard<E> {
    events: E,
    layout: Layout,
    held: usize,
}

impl<E: Events> UinputKeyboard<E> {
    fn new(events: E, layout: Layout) -> Self {
        Self {
            events,
            layout,
            held: 0,
        }
    }

    fn char_keys(&self, char: char) -> Result<Keys> {
        let keys = self.layout.char_keys(char);
        keys.ok_or(Error::NoKeycode(Key::Char(char)))
    }

    fn down(&mut self, keys: &Keys) -> Result<()> {
        for &code in keys.modifiers.iter().chain([&keys.code]) {
            self.events.send(&[(KEY, code, 1)])?;
        }
        Ok(())
    }

    fn up(&mut self, keys: &Keys) -> Result<()> {
        for &code in [&keys.code].into_iter().chain(keys.modifiers.iter().rev()) {
            self.events.send(&[(KEY, code, 0)])?;
        }
        Ok(())
    }
}

impl<E: Events> Keyboard for UinputKeyboard<E> {
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        let keys = self.layout.key_keys(key).ok_or(Error::NoKeycode(key))?;
        match direction {
            Direction::Press => {
                self.held = self.held.saturating_add(1);
                self.down(&keys)
            }
            Direction::Release => {
                self.held = self.held.saturating_sub(1);
                self.up(&keys)?;
                if self.held == 0 {
                    thread::sleep(timing::UINPUT_DRAIN);
                }
                Ok(())
            }
        }
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        let strokes = text
            .chars()
            .map(|char| self.char_keys(char))
            .collect::<Result<Vec<_>>>()?;
        for keys in strokes {
            self.down(&keys)?;
            self.up(&keys)?;
        }
        thread::sleep(timing::UINPUT_DRAIN);
        Ok(())
    }

    fn can_type(&mut self, text: &str) -> Result<bool> {
        Ok(text.chars().all(|char| self.char_keys(char).is_ok()))
    }
}

/// Buttons and the wheel. The compositor accelerates relative motion and maps absolute motion
/// to outputs its own way, so no event puts the pointer at a known place: moves are
/// [`Error::UnsupportedOperation`].
struct UinputPointer<E> {
    events: E,
    held: usize,
}

impl<E: Events> UinputPointer<E> {
    fn new(events: E) -> Self {
        Self { events, held: 0 }
    }
}

impl<E: Events> Pointer for UinputPointer<E> {
    fn move_to(&mut self, _: i32, _: i32) -> Result<()> {
        Err(Error::UnsupportedOperation(Operation::MoveTo))
    }

    fn move_by(&mut self, _: i32, _: i32) -> Result<()> {
        Err(Error::UnsupportedOperation(Operation::MoveBy))
    }

    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        let code = evdev::button_code(button);
        match direction {
            Direction::Press => {
                self.held = self.held.saturating_add(1);
                self.events.send(&[(KEY, code, 1)])
            }
            Direction::Release => {
                self.held = self.held.saturating_sub(1);
                self.events.send(&[(KEY, code, 0)])?;
                if self.held == 0 {
                    thread::sleep(timing::UINPUT_DRAIN);
                }
                Ok(())
            }
        }
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        let mut events = Vec::new();
        if dx != 0 {
            events.push((RELATIVE, REL_HWHEEL, dx));
        }
        if dy != 0 {
            events.push((RELATIVE, REL_WHEEL, dy.saturating_neg()));
        }
        if !events.is_empty() {
            self.events.send(&events)?;
            thread::sleep(timing::UINPUT_DRAIN);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use super::*;

    type Reports = Vec<Vec<Event>>;

    #[derive(Clone, Default)]
    struct Sent(Arc<Mutex<Reports>>);

    impl Sent {
        fn reports(&self) -> Reports {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }
    }

    impl Events for Sent {
        fn send(&mut self, events: &[Event]) -> Result<()> {
            let mut reports = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            reports.push(events.to_vec());
            Ok(())
        }
    }

    fn keyboard() -> (UinputKeyboard<Sent>, Sent) {
        keyboard_with(Layout::Us(Keymap::us()))
    }

    fn keyboard_with(layout: Layout) -> (UinputKeyboard<Sent>, Sent) {
        let sent = Sent::default();
        (UinputKeyboard::new(sent.clone(), layout), sent)
    }

    const DE: &str = include_str!("../proto/xkb/fixtures/de.xkb");

    fn german() -> Layout {
        Layout::Compiled(CompiledKeymap::parse(DE).unwrap())
    }

    const A: u16 = 30;
    const ONE: u16 = 2;

    #[test]
    fn a_letter_is_its_key_and_a_capital_brings_shift() {
        let (mut keyboard, sent) = keyboard();
        keyboard.type_text("aA").unwrap();
        let expected = [
            (KEY, A, 1),
            (KEY, A, 0),
            (KEY, KEY_LEFTSHIFT, 1),
            (KEY, A, 1),
            (KEY, A, 0),
            (KEY, KEY_LEFTSHIFT, 0),
        ];
        assert_eq!(sent.reports(), expected.map(|event| vec![event]));
    }

    #[test]
    fn a_character_off_the_us_keyboard_sends_nothing() {
        let (mut keyboard, sent) = keyboard();
        let result = keyboard.type_text("aé");
        assert!(
            matches!(result, Err(Error::NoKeycode(Key::Char('é')))),
            "{result:?}"
        );
        assert_eq!(sent.reports(), Vec::<Vec<_>>::new());
        assert!(!keyboard.can_type("aé").unwrap());
        assert!(keyboard.can_type("Hello, World!").unwrap());
    }

    #[test]
    fn a_shifted_key_is_released_before_its_shift() {
        let (mut keyboard, sent) = keyboard();
        keyboard.key(Key::Char('!'), Direction::Press).unwrap();
        keyboard.key(Key::Char('!'), Direction::Release).unwrap();
        let expected = [
            (KEY, KEY_LEFTSHIFT, 1),
            (KEY, ONE, 1),
            (KEY, ONE, 0),
            (KEY, KEY_LEFTSHIFT, 0),
        ];
        assert_eq!(sent.reports(), expected.map(|event| vec![event]));
    }

    #[test]
    fn modifiers_and_named_keys_have_their_keys() {
        let (mut keyboard, sent) = keyboard();
        for key in [
            Key::Modifier(crate::Modifier::Control),
            Key::Modifier(crate::Modifier::Super),
            Key::Named(crate::Named::Enter),
        ] {
            keyboard.key(key, Direction::Press).unwrap();
        }
        assert_eq!(
            sent.reports(),
            [29, 125, 28].map(|code| vec![(KEY, code, 1)])
        );
    }

    #[test]
    fn scrolling_down_turns_the_wheel_toward_the_user() {
        let sent = Sent::default();
        let mut pointer = UinputPointer::new(sent.clone());
        pointer.scroll(2, 3).unwrap();
        pointer.scroll(0, 0).unwrap();
        let expected = vec![vec![(RELATIVE, REL_HWHEEL, 2), (RELATIVE, REL_WHEEL, -3)]];
        assert_eq!(sent.reports(), expected);
    }

    #[test]
    fn a_click_is_the_buttons_code_down_then_up() {
        let sent = Sent::default();
        let mut pointer = UinputPointer::new(sent.clone());
        pointer.button(Button::Right, Direction::Press).unwrap();
        pointer.button(Button::Right, Direction::Release).unwrap();
        assert_eq!(
            sent.reports(),
            [vec![(KEY, 0x111, 1)], vec![(KEY, 0x111, 0)]]
        );
    }

    #[test]
    fn a_move_is_an_operation_the_pointer_lacks_and_sends_nothing() {
        let sent = Sent::default();
        let mut pointer = UinputPointer::new(sent.clone());
        let moved_to = pointer.move_to(1, 2);
        assert!(matches!(
            moved_to,
            Err(Error::UnsupportedOperation(Operation::MoveTo))
        ));
        let moved_by = pointer.move_by(1, 2);
        assert!(matches!(
            moved_by,
            Err(Error::UnsupportedOperation(Operation::MoveBy))
        ));
        assert_eq!(sent.reports(), Reports::new());
    }

    #[test]
    fn a_device_file_the_user_cannot_write_names_the_permission() {
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(matches!(
            not_created(denied),
            Error::NotPermitted(Permission::Uinput)
        ));
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert!(matches!(not_created(missing), Error::Connect(_)));
    }

    #[test]
    fn the_devices_are_named_after_the_app() {
        let (keyboard, pointer) = devices(Path::new(DEVICE), "notes-sync", &german());
        assert_eq!(keyboard.name, "notes-sync keyboard");
        assert_eq!(pointer.name, "notes-sync pointer");
    }

    #[test]
    fn a_keymap_gives_the_keyboard_its_keys_and_types_through_them() {
        const Z: u16 = 21;
        const Q: u16 = 16;
        const LEVEL3: u16 = 84;
        let (device, _) = devices(Path::new(DEVICE), "letme", &german());
        assert!(device.keys.contains(&Z) && device.keys.contains(&LEVEL3));
        let (mut keyboard, sent) = keyboard_with(german());
        keyboard.type_text("z@").unwrap();
        let expected = [
            (KEY, Z, 1),
            (KEY, Z, 0),
            (KEY, LEVEL3, 1),
            (KEY, Q, 1),
            (KEY, Q, 0),
            (KEY, LEVEL3, 0),
        ];
        assert_eq!(sent.reports(), expected.map(|event| vec![event]));
        assert!(keyboard.can_type("äöü").unwrap());
        assert!(!keyboard.can_type("я").unwrap());
    }

    #[test]
    fn a_keymap_file_that_cannot_be_read_or_holds_no_keymap_fails_to_connect() {
        let dir = std::env::temp_dir().join(format!("letme-uinput-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.xkb");
        let unreadable = backends(Path::new(DEVICE), "letme", Some(&missing));
        assert!(matches!(
            unreadable,
            Err(Error::Keymap { cause: Some(_), .. })
        ));
        let junk = dir.join("junk.xkb");
        fs::write(&junk, "not a keymap").unwrap();
        let unparsable = backends(Path::new(DEVICE), "letme", Some(&junk));
        assert!(matches!(
            unparsable,
            Err(Error::Keymap { cause: None, file, .. }) if file == junk
        ));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_keyboard_has_every_us_key() {
        let us = Keymap::us();
        let codes: Vec<u32> = us.codes().collect();
        for code in [1, 2, 14, 15, 28, 29, 30, 42, 56, 57, 59, 110, 125, 194] {
            assert!(codes.contains(&code), "{code}");
        }
    }
}
