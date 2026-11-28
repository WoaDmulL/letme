use std::sync::Arc;

use super::connection::{Connection, removed};
use super::devices::Layout;
use super::{Shared, lock};
use crate::backend::{Direction, Keyboard};
use crate::proto::ei::Interface;
use crate::proto::ei::input::{self, State};
use crate::proto::keysym::{self, char_keysyms};
use crate::proto::xkb::{CompiledKeymap, Keymap, Stroke, modifier_keysyms};
use crate::{Capability, Error, Key, ProtocolError, Result};

/// Keys through the EIS server's keyboard device. The server reads them with the keymap it sent,
/// so a character is the key and level that type it in the active layout. A character the layout
/// lacks goes to the server's text device as its keysym, where it has one: `KWin` does, mutter
/// does not.
pub(crate) struct EiKeyboard {
    connection: Shared,
    /// What a server that sends no keymap gets: the keys of a US layout.
    us: Keymap,
    held: Vec<Held>,
}

/// A key [`Keyboard::key`] pressed and has not released.
struct Held {
    key: Key,
    device: u64,
    down: Down,
}

enum Down {
    /// The key's code, and the modifier keys pressed for its level.
    Keys { code: u32, modifiers: Vec<u32> },
    /// The keysym of a key the layout lacks, on the `ei_text` object.
    Keysym { text: u64, keysym: u32 },
}

/// How a character goes out.
enum Typed {
    Stroke(Stroke),
    /// On the text device.
    Keysym(u32),
}

/// How a device's keyboard reads keys.
enum Lookup<'a> {
    /// By the keymap the server sent, in its active group and with its locked modifiers.
    Compiled {
        keymap: &'a CompiledKeymap,
        group: u32,
        locked: u32,
    },
    Us(&'a Keymap),
}

impl EiKeyboard {
    pub(crate) fn new(connection: Shared) -> Self {
        Self {
            connection,
            us: Keymap::us(),
            held: Vec::new(),
        }
    }
}

impl Keyboard for EiKeyboard {
    /// A key `letme` did not press is not down on its device, so its release sends nothing.
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        let shared = Arc::clone(&self.connection);
        let mut connection = lock(&shared);
        match direction {
            Direction::Press => self.press(&mut connection, key),
            Direction::Release => self.release(&mut connection, key),
        }
    }

    /// The modifiers the server says are down on its keyboard device. A compositor that keeps one
    /// state for the seat's keyboards counts one held on a real keyboard; locked ones, such as
    /// Caps Lock, are not down.
    fn modifiers_held(&mut self) -> Result<bool> {
        let shared = Arc::clone(&self.connection);
        let mut connection = lock(&shared);
        let device = keyboard_device(&mut connection)?;
        let down = connection
            .device(device)
            .is_some_and(|device| device.modifiers.depressed != 0);
        Ok(down && self.held.is_empty())
    }

    /// Finds a way to type every character before it sends any, so text that cannot be typed is
    /// not typed in part.
    fn type_text(&mut self, text: &str) -> Result<()> {
        let shared = Arc::clone(&self.connection);
        let mut connection = lock(&shared);
        let device = keyboard_device(&mut connection)?;
        let text_device = text_device(&connection);
        let plan = {
            let lookup = self.lookup(&connection, device)?;
            text.chars()
                .map(|char| typed(&lookup, text_device, char))
                .collect::<Result<Vec<_>>>()?
        };
        connection.start_emulating(device)?;
        let keyboard = keyboard_object(&connection, device)?;
        let held = self.held_codes(device);
        let mut keysyms_to = None;
        for step in plan {
            match step {
                Typed::Stroke(stroke) => tap(&mut connection, device, keyboard, stroke, &held)?,
                Typed::Keysym(keysym) => keysyms_to = Some(tap_keysym(&mut connection, keysym)?),
            }
        }
        if let Some(used) = keysyms_to {
            self.stop_unless_held(&mut connection, used)?;
        }
        self.finish(&mut connection, device)
    }

    /// A server with a keymap `letme` cannot read types nothing, so the text is pasted.
    fn can_type(&mut self, text: &str) -> Result<bool> {
        let shared = Arc::clone(&self.connection);
        let mut connection = lock(&shared);
        let device = keyboard_device(&mut connection)?;
        let Ok(lookup) = self.lookup(&connection, device) else {
            return Ok(false);
        };
        let keysyms = text_device(&connection).is_some();
        Ok(keysyms || text.chars().all(|char| lookup.char_stroke(char).is_some()))
    }
}

impl EiKeyboard {
    /// Counts the key as held before its events go out, so a failure halfway is undone.
    fn press(&mut self, connection: &mut Connection, key: Key) -> Result<()> {
        let device = keyboard_device(connection)?;
        let Some(stroke) = self.lookup(connection, device)?.key_stroke(key) else {
            return self.press_keysym(connection, key);
        };
        connection.start_emulating(device)?;
        let keyboard = keyboard_object(connection, device)?;
        let held = self.held_codes(device);
        let modifiers: Vec<u32> = stroke
            .modifiers
            .into_iter()
            .filter(|code| !held.contains(code))
            .collect();
        self.held.push(Held {
            key,
            device,
            down: Down::Keys {
                code: stroke.code,
                modifiers: modifiers.clone(),
            },
        });
        for code in modifiers.into_iter().chain([stroke.code]) {
            connection.send_frame(device, input::key(keyboard, code, State::Pressed))?;
        }
        connection.roundtrip()
    }

    /// Presses a key the layout lacks as its keysym on the text device, only while no other key is
    /// held: the protocol does not say how a keysym combines with held keys, and `KWin` types it on
    /// a keymap of its own, without the held modifiers.
    fn press_keysym(&mut self, connection: &mut Connection, key: Key) -> Result<()> {
        text_device(connection)
            .filter(|_| self.held.is_empty() && !matches!(key, Key::Modifier(_)))
            .ok_or(Error::NoKeycode(key))?;
        let (device, text) = resumed_text_device(connection)?;
        connection.start_emulating(device)?;
        let keysym = keysym::keysym(key);
        self.held.push(Held {
            key,
            device,
            down: Down::Keysym { text, keysym },
        });
        let press = input::text_keysym(text, keysym, State::Pressed);
        connection.send_frame(device, press)?;
        connection.roundtrip()
    }

    /// A paused or removed device has let go of its keys already.
    fn release(&mut self, connection: &mut Connection, key: Key) -> Result<()> {
        let Some(index) = self.held.iter().rposition(|held| held.key == key) else {
            return Ok(());
        };
        let held = self.held.remove(index);
        connection.roundtrip()?;
        if !connection
            .device(held.device)
            .is_some_and(|device| device.resumed)
        {
            return Ok(());
        }
        connection.start_emulating(held.device)?;
        match &held.down {
            Down::Keys { code, modifiers } => {
                let keyboard = keyboard_object(connection, held.device)?;
                for &released in release_order(code, modifiers) {
                    let release = input::key(keyboard, released, State::Released);
                    connection.send_frame(held.device, release)?;
                }
            }
            &Down::Keysym { text, keysym } => {
                let release = input::text_keysym(text, keysym, State::Released);
                connection.send_frame(held.device, release)?;
            }
        }
        self.finish(connection, held.device)
    }

    fn finish(&self, connection: &mut Connection, device: u64) -> Result<()> {
        self.stop_unless_held(connection, device)?;
        connection.roundtrip()
    }

    /// Ends the emulation once no key is held on the device, so the server can tell the user that
    /// `letme` has stopped.
    fn stop_unless_held(&self, connection: &mut Connection, device: u64) -> Result<()> {
        if self.held.iter().all(|held| held.device != device) {
            connection.stop_emulating(device)?;
        }
        Ok(())
    }

    fn held_codes(&self, device: u64) -> Vec<u32> {
        self.held
            .iter()
            .filter(|held| held.device == device)
            .filter_map(|held| match &held.down {
                Down::Keys { code, modifiers } => Some((code, modifiers)),
                Down::Keysym { .. } => None,
            })
            .flat_map(|(&code, modifiers)| modifiers.iter().copied().chain([code]))
            .collect()
    }

    fn lookup<'a>(&'a self, connection: &'a Connection, device: u64) -> Result<Lookup<'a>> {
        let device = connection
            .device(device)
            .ok_or_else(|| removed(Capability::Keyboard))?;
        match &device.layout {
            Layout::Compiled(keymap) => Ok(Lookup::Compiled {
                keymap,
                group: device.modifiers.group,
                locked: device.modifiers.locked,
            }),
            Layout::Missing => Ok(Lookup::Us(&self.us)),
            Layout::Unreadable => Err(Error::Protocol(ProtocolError::new(
                "the EIS server sent a keymap letme cannot read",
            ))),
        }
    }
}

impl Lookup<'_> {
    /// The key that types `char` in the active group.
    fn char_stroke(&self, char: char) -> Option<Stroke> {
        let keysyms: Vec<u32> = char_keysyms(char).collect();
        match self {
            Self::Compiled {
                keymap,
                group,
                locked,
            } => keymap.stroke(&keysyms, *group, *locked),
            Self::Us(us) => us_stroke(us, &keysyms),
        }
    }

    /// The key [`Keyboard::key`] presses for `key`. A key the active group lacks is the one that
    /// has it in another group: apps match a shortcut's letter in every group, so on a Russian
    /// layout Ctrl and the key of `v` in the US group pastes.
    fn key_stroke(&self, key: Key) -> Option<Stroke> {
        let keysyms: Vec<u32> = keysym::keysyms(key).collect();
        match (self, key) {
            (Self::Us(us), _) => us_stroke(us, &keysyms),
            (Self::Compiled { keymap, group, .. }, Key::Modifier(_)) => {
                let code = keymap.modifier_key(modifier_keysyms(keysym::keysym(key)), *group)?;
                Some(Stroke {
                    code,
                    modifiers: Vec::new(),
                })
            }
            (
                Self::Compiled {
                    keymap,
                    group,
                    locked,
                },
                Key::Char(_) | Key::Named(_),
            ) => keymap
                .stroke(&keysyms, *group, *locked)
                .or_else(|| keymap.stroke_in_other_groups(&keysyms, *group, *locked)),
        }
    }
}

/// The key of a US layout that types one of `keysyms`, with Shift for a second level.
fn us_stroke(us: &Keymap, keysyms: &[u32]) -> Option<Stroke> {
    let (code, shifted) = keysyms.iter().find_map(|&keysym| us.key(keysym))?;
    let shift = us
        .key(keysym::SHIFT)
        .map(|(shift, _)| shift)
        .filter(|_| shifted);
    Some(Stroke {
        code,
        modifiers: shift.into_iter().collect(),
    })
}

fn typed(lookup: &Lookup<'_>, text_device: Option<u64>, char: char) -> Result<Typed> {
    if let Some(stroke) = lookup.char_stroke(char) {
        return Ok(Typed::Stroke(stroke));
    }
    text_device
        .map(|_| Typed::Keysym(keysym::char_keysym(char)))
        .ok_or(Error::NoKeycode(Key::Char(char)))
}

fn tap(
    connection: &mut Connection,
    device: u64,
    keyboard: u64,
    stroke: Stroke,
    held: &[u32],
) -> Result<()> {
    let modifiers: Vec<u32> = stroke
        .modifiers
        .into_iter()
        .filter(|code| !held.contains(code))
        .collect();
    let presses = modifiers.iter().map(|&code| (code, State::Pressed));
    let tap = [
        (stroke.code, State::Pressed),
        (stroke.code, State::Released),
    ];
    let releases = modifiers.iter().rev().map(|&code| (code, State::Released));
    for (code, state) in presses.chain(tap).chain(releases) {
        connection.send_frame(device, input::key(keyboard, code, state))?;
    }
    Ok(())
}

/// The text device this went to.
fn tap_keysym(connection: &mut Connection, keysym: u32) -> Result<u64> {
    let (device, text) = resumed_text_device(connection)?;
    connection.start_emulating(device)?;
    for state in [State::Pressed, State::Released] {
        let event = input::text_keysym(text, keysym, state);
        connection.send_frame(device, event)?;
    }
    Ok(device)
}

fn release_order<'a>(code: &'a u32, modifiers: &'a [u32]) -> impl Iterator<Item = &'a u32> {
    [code].into_iter().chain(modifiers.iter().rev())
}

/// The first keyboard device, once resumed, and once the server has sent what changed: a layout
/// switch changes the group, a new keymap brings a new device.
fn keyboard_device(connection: &mut Connection) -> Result<u64> {
    connection.roundtrip()?;
    connection.resumed(Capability::Keyboard, |connection| {
        first_with(connection, Interface::Keyboard)
    })
}

/// The first text device, once resumed, and its `ei_text` object.
fn resumed_text_device(connection: &mut Connection) -> Result<(u64, u64)> {
    let device = connection.resumed(Capability::Keyboard, text_device)?;
    let text = interface_object(connection, device, Interface::Text)?;
    Ok((device, text))
}

fn text_device(connection: &Connection) -> Option<u64> {
    first_with(connection, Interface::Text)
}

fn first_with(connection: &Connection, interface: Interface) -> Option<u64> {
    let devices = connection.devices();
    let device = devices
        .iter()
        .find(|device| device.done && device.has(interface))?;
    Some(device.id)
}

fn keyboard_object(connection: &Connection, device: u64) -> Result<u64> {
    interface_object(connection, device, Interface::Keyboard)
}

/// The device was resumed and nothing was read since, so it still has `interface`.
fn interface_object(connection: &Connection, device: u64, interface: Interface) -> Result<u64> {
    connection
        .device(device)
        .and_then(|device| device.object(interface))
        .ok_or_else(|| removed(Capability::Keyboard))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::super::fake_server::{
        self, KEYBOARD, KEYBOARD_DEVICE, Log, Reply, SEAT, Setup, TEXT_DEVICE,
    };
    use super::*;
    use crate::Modifier;

    const DE: &str = include_str!("../../proto/xkb/fixtures/de.xkb");
    const US_RU: &str = include_str!("../../proto/xkb/fixtures/us-ru.xkb");

    const SHIFT: u32 = 42;
    const CONTROL: u32 = 29;
    const LEVEL3: u32 = 84;

    fn keyboard(keymap: Option<&str>) -> (EiKeyboard, Log) {
        keyboard_with(keymap, |_, _| Reply::default())
    }

    fn keyboard_with(
        keymap: Option<&str>,
        extra: impl FnMut(&fake_server::Request, &Log) -> Reply + Send + 'static,
    ) -> (EiKeyboard, Log) {
        let setup = Setup {
            keymap: keymap.map(str::to_owned),
            ..Setup::default()
        };
        let (stream, log) = fake_server::serve_with(setup, extra);
        let connection = Connection::open(stream, "letme-test").unwrap();
        (EiKeyboard::new(Arc::new(Mutex::new(connection))), log)
    }

    /// A keyboard on a server that also offers a text device, as `KWin` does.
    fn keyboard_with_text(keymap: &str) -> (EiKeyboard, Log) {
        let setup = Setup {
            keymap: Some(keymap.to_owned()),
            text: true,
            ..Setup::default()
        };
        let (stream, log) = fake_server::serve(setup);
        let connection = Connection::open(stream, "letme-test").unwrap();
        (EiKeyboard::new(Arc::new(Mutex::new(connection))), log)
    }

    const CYRILLIC_EF: u32 = 0x0100_0444;

    /// The second layout group active, as the server tells after a layout switch.
    fn second_group(request: &fake_server::Request, _: &Log) -> Reply {
        if !request.is(SEAT, 1) {
            return Reply::default();
        }
        Reply::of(vec![fake_server::message(KEYBOARD, 3, |args| {
            args.uint(50).uint(0).uint(0).uint(0).uint(1);
        })])
    }

    /// The server's modifier state for its keyboard, sent once the seat is bound.
    fn modifier_state(
        depressed: u32,
        locked: u32,
    ) -> impl FnMut(&fake_server::Request, &Log) -> Reply {
        move |request, _| {
            if !request.is(SEAT, 1) {
                return Reply::default();
            }
            Reply::of(vec![fake_server::message(KEYBOARD, 3, |args| {
                args.uint(50).uint(depressed).uint(locked).uint(0).uint(0);
            })])
        }
    }

    #[test]
    fn a_modifier_the_server_has_down_is_held_and_a_locked_one_is_not() {
        const SUPER: u32 = 0x40;
        const LOCK: u32 = 0x02;
        let (mut held, _) = keyboard_with(Some(DE), modifier_state(SUPER, 0));
        assert!(held.modifiers_held().unwrap());
        let (mut locked, _) = keyboard_with(Some(DE), modifier_state(0, LOCK));
        assert!(!locked.modifiers_held().unwrap());
        let (mut none, _) = keyboard(Some(DE));
        assert!(!none.modifiers_held().unwrap());
    }

    fn tap(code: u32) -> [(u32, bool); 2] {
        [(code, true), (code, false)]
    }

    #[test]
    fn text_takes_the_level_keys_each_character_needs() {
        let (mut keyboard, log) = keyboard(Some(DE));
        keyboard.type_text("zY@").unwrap();
        let mut expected = tap(21).to_vec();
        expected.extend([(SHIFT, true), (44, true), (44, false), (SHIFT, false)]);
        expected.extend([(LEVEL3, true), (16, true), (16, false), (LEVEL3, false)]);
        assert_eq!(log.keys(), expected);
    }

    #[test]
    fn text_the_layout_cannot_type_types_none_of_it() {
        let (mut keyboard, log) = keyboard(Some(DE));
        let error = keyboard.type_text("aф").unwrap_err();
        assert!(
            matches!(error, Error::NoKeycode(Key::Char('ф'))),
            "{error:?}"
        );
        assert!(log.keys().is_empty());
        assert!(keyboard.can_type("äöü€").unwrap());
        assert!(!keyboard.can_type("aф").unwrap());
    }

    #[test]
    fn text_follows_the_active_group() {
        let (mut keyboard, log) = keyboard_with(Some(US_RU), second_group);
        assert!(!keyboard.can_type("v").unwrap());
        keyboard.type_text("м").unwrap();
        assert_eq!(log.keys(), tap(47));
    }

    #[test]
    fn a_shortcut_letter_the_active_group_lacks_is_its_key_in_another_group() {
        let (mut keyboard, log) = keyboard_with(Some(US_RU), second_group);
        let control = Key::Modifier(Modifier::Control);
        keyboard.key(control, Direction::Press).unwrap();
        keyboard.key(Key::Char('v'), Direction::Press).unwrap();
        keyboard.key(Key::Char('v'), Direction::Release).unwrap();
        keyboard.key(control, Direction::Release).unwrap();
        let expected = [(CONTROL, true), (47, true), (47, false), (CONTROL, false)];
        assert_eq!(log.keys(), expected);
    }

    #[test]
    fn a_held_key_releases_the_modifiers_pressed_for_it_after_itself() {
        let (mut keyboard, log) = keyboard(Some(DE));
        keyboard.key(Key::Char('@'), Direction::Press).unwrap();
        keyboard.key(Key::Char('@'), Direction::Release).unwrap();
        keyboard.key(Key::Char('@'), Direction::Release).unwrap();
        let expected = [(LEVEL3, true), (16, true), (16, false), (LEVEL3, false)];
        assert_eq!(log.keys(), expected);
    }

    #[test]
    fn a_held_shift_is_not_pressed_again_for_a_capital() {
        let (mut keyboard, log) = keyboard(Some(DE));
        let shift = Key::Modifier(Modifier::Shift);
        keyboard.key(shift, Direction::Press).unwrap();
        keyboard.type_text("A").unwrap();
        keyboard.key(shift, Direction::Release).unwrap();
        let expected = [(SHIFT, true), (30, true), (30, false), (SHIFT, false)];
        assert_eq!(log.keys(), expected);
    }

    #[test]
    fn a_server_without_a_keymap_gets_the_keys_of_a_us_layout() {
        let (mut keyboard, log) = keyboard(None);
        keyboard.type_text("y!").unwrap();
        let mut expected = tap(21).to_vec();
        expected.extend([(SHIFT, true), (2, true), (2, false), (SHIFT, false)]);
        assert_eq!(log.keys(), expected);
        assert!(!keyboard.can_type("é").unwrap());
    }

    #[test]
    fn a_keymap_letme_cannot_read_types_nothing() {
        let (mut keyboard, log) = keyboard(Some("not a keymap"));
        assert!(!keyboard.can_type("a").unwrap());
        let error = keyboard.type_text("a").unwrap_err();
        assert!(matches!(error, Error::Protocol(_)), "{error:?}");
        assert!(log.keys().is_empty());
    }

    #[test]
    fn a_character_the_layout_lacks_goes_to_the_text_device_as_its_keysym() {
        let (mut keyboard, log) = keyboard_with_text(DE);
        keyboard.type_text("aф").unwrap();
        assert_eq!(log.keys(), tap(30));
        assert_eq!(log.keysyms(), [(CYRILLIC_EF, true), (CYRILLIC_EF, false)]);
    }

    #[test]
    fn the_text_devices_emulation_ends_with_the_text() {
        let (mut keyboard, log) = keyboard_with_text(DE);
        keyboard.type_text("ф").unwrap();
        let emulation: Vec<u32> = log
            .opcodes(TEXT_DEVICE)
            .into_iter()
            .skip_while(|&opcode| opcode == 4)
            .collect();
        assert_eq!(emulation, [1, 3, 3, 2]);
    }

    #[test]
    fn a_server_with_a_text_device_can_type_what_the_layout_lacks() {
        let (mut with_text, _) = keyboard_with_text(DE);
        assert!(with_text.can_type("aф").unwrap());
        let (mut without, _) = keyboard(Some(DE));
        assert!(!without.can_type("aф").unwrap());
    }

    #[test]
    fn a_key_the_layout_lacks_is_held_as_its_keysym_until_released() {
        let (mut keyboard, log) = keyboard_with_text(DE);
        keyboard.key(Key::Char('ф'), Direction::Press).unwrap();
        assert_eq!(log.keysyms(), [(CYRILLIC_EF, true)]);
        keyboard.key(Key::Char('ф'), Direction::Release).unwrap();
        assert_eq!(log.keysyms(), [(CYRILLIC_EF, true), (CYRILLIC_EF, false)]);
        assert_eq!(log.keys(), []);
    }

    #[test]
    fn a_shortcut_on_a_key_the_layout_lacks_is_refused_even_with_a_text_device() {
        let (mut keyboard, log) = keyboard_with_text(DE);
        let control = Key::Modifier(Modifier::Control);
        keyboard.key(control, Direction::Press).unwrap();
        let error = keyboard.key(Key::Char('ф'), Direction::Press).unwrap_err();
        assert!(
            matches!(error, Error::NoKeycode(Key::Char('ф'))),
            "{error:?}"
        );
        assert_eq!(log.keysyms(), []);
    }

    /// The server removes the keyboard device once `letme` starts to type, as `KWin` does when a
    /// new keymap brings a new device, and drops each request to it after that.
    fn removed_keyboard() -> impl FnMut(&fake_server::Request, &Log) -> Reply {
        let mut removed = false;
        move |request, _| {
            let to_keyboard = request.object == KEYBOARD_DEVICE || request.object == KEYBOARD;
            if removed && to_keyboard {
                return Reply::of(vec![fake_server::invalid_object(request.object)]);
            }
            if !request.is(KEYBOARD_DEVICE, 1) {
                return Reply::default();
            }
            removed = true;
            Reply::of(vec![
                fake_server::serial_event(KEYBOARD, 0),
                fake_server::serial_event(KEYBOARD_DEVICE, 0),
            ])
        }
    }

    #[test]
    fn typing_into_a_keyboard_the_server_removed_fails() {
        let (mut keyboard, _log) = keyboard_with(Some(DE), removed_keyboard());
        let error = keyboard.type_text("a").unwrap_err();
        assert!(matches!(error, Error::Protocol(_)), "{error:?}");
    }

    const REPLACEMENT_DEVICE: u64 = 0xff00_0000_0000_0050;
    const REPLACEMENT: u64 = 0xff00_0000_0000_0051;

    /// The server keeps the keyboard paused, and removes it after the first roundtrip that
    /// follows its `ready`, as `KWin` does when a new keymap comes: with a replacement without a
    /// keymap, which resumes once ready, when `replaced`.
    fn removed_while_paused(replaced: bool) -> impl FnMut(&fake_server::Request, &Log) -> Reply {
        let (mut ready, mut removed) = (false, false);
        move |request, _| {
            if request.is(REPLACEMENT_DEVICE, 4) {
                return Reply::of(vec![fake_server::serial_event(REPLACEMENT_DEVICE, 7)]);
            }
            if request.is(KEYBOARD_DEVICE, 4) {
                ready = true;
            }
            if !ready || removed || !request.is(fake_server::CONNECTION, 0) {
                return Reply::default();
            }
            removed = true;
            let mut events = vec![
                fake_server::serial_event(KEYBOARD, 0),
                fake_server::serial_event(KEYBOARD_DEVICE, 0),
            ];
            if replaced {
                let keyboard = [(REPLACEMENT, "ei_keyboard")];
                let device =
                    fake_server::device(&Setup::default(), REPLACEMENT_DEVICE, &keyboard, false);
                events.extend(device);
            }
            Reply::later(events)
        }
    }

    fn paused_keyboard(replaced: bool) -> (EiKeyboard, Log) {
        let setup = Setup {
            keymap: Some(DE.to_owned()),
            resume: false,
            ..Setup::default()
        };
        let (stream, log) = fake_server::serve_with(setup, removed_while_paused(replaced));
        let connection = Connection::open(stream, "letme-test").unwrap();
        (EiKeyboard::new(Arc::new(Mutex::new(connection))), log)
    }

    #[test]
    fn a_keyboard_replaced_while_letme_waits_types_by_the_replacements_keymap() {
        let (mut keyboard, log) = paused_keyboard(true);
        keyboard.type_text("z").unwrap();
        let requests = log.requests();
        let keys: Vec<u32> = requests
            .iter()
            .filter(|request| request.is(REPLACEMENT, 1))
            .map(|request| request.args().uint().unwrap())
            .collect();
        assert_eq!(keys, [44, 44]);
        assert!(log.keys().is_empty());
    }

    #[test]
    fn a_keyboard_removed_while_letme_waits_with_none_to_follow_disconnects() {
        let (mut keyboard, log) = paused_keyboard(false);
        let error = keyboard.type_text("z").unwrap_err();
        assert!(matches!(error, Error::Disconnected(_)), "{error:?}");
        let reason = std::error::Error::source(&error).unwrap().to_string();
        let expected = "the EIS server removed letme's keyboard and gave it no other";
        assert_eq!(reason, expected);
        assert!(log.keys().is_empty());
    }

    #[test]
    fn keys_go_in_frames_inside_an_emulation_that_lasts_while_a_key_is_held() {
        let (mut keyboard, log) = keyboard(Some(DE));
        keyboard.key(Key::Char('a'), Direction::Press).unwrap();
        let held = log.opcodes(KEYBOARD_DEVICE);
        keyboard.key(Key::Char('a'), Direction::Release).unwrap();
        let after = log.opcodes(KEYBOARD_DEVICE);
        let emulation = |opcodes: &[u32]| {
            let after_ready = opcodes.iter().skip_while(|&&opcode| opcode == 4);
            after_ready.copied().collect::<Vec<_>>()
        };
        assert_eq!(emulation(&held), [1, 3]);
        assert_eq!(emulation(&after), [1, 3, 3, 2]);
    }
}
