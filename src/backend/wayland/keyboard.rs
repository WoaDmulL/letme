use std::io::{self, Write};
use std::iter::{self, Peekable};
use std::os::fd::AsFd;
use std::str::Chars;
use std::sync::Arc;
use std::thread;

use super::{Connection, Shared, lock};
use crate::backend::{Direction, Keyboard, timing};
use crate::proto::keysym::{self, char_keysym};
use crate::proto::wayland::input::{self, State};
use crate::proto::xkb::{self, Keymap};
use crate::{Error, Key, ProtocolError, Result};

/// Keys through `zwp_virtual_keyboard_v1`, with a [`Keymap`] `letme` writes.
pub(crate) struct WaylandKeyboard {
    connection: Shared,
    keyboard: u32,
    /// The keymap the compositor has; `None` until the first key.
    keymap: Option<Keymap>,
    held: Vec<Held>,
}

/// A key [`Keyboard::key`] pressed: its evdev code, and the code of the Shift pressed for it.
struct Held {
    key: Key,
    code: u32,
    shift: Option<u32>,
}

impl WaylandKeyboard {
    pub(crate) fn new(connection: Shared, manager: u32, seat: u32) -> Result<Self> {
        let keyboard = {
            let mut connection = lock(&connection);
            let keyboard = connection.new_id();
            connection.send(input::create_virtual_keyboard(manager, seat, keyboard))?;
            keyboard
        };
        Ok(Self {
            connection,
            keyboard,
            keymap: None,
            held: Vec::new(),
        })
    }
}

impl Keyboard for WaylandKeyboard {
    /// A key `letme` did not press is not down on its keyboard, so its release sends nothing.
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        let shared = Arc::clone(&self.connection);
        let mut connection = lock(&shared);
        match direction {
            Direction::Press => self.press(&mut connection, key)?,
            Direction::Release => self.release(&mut connection, key)?,
        }
        if matches!(key, Key::Modifier(_)) {
            connection.send(input::modifiers(self.keyboard, self.modifiers()))?;
        }
        connection.roundtrip().map(drop)
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        let shared = Arc::clone(&self.connection);
        let mut connection = lock(&shared);
        let mut chars = text.chars().peekable();
        while let Some(&first) = chars.peek() {
            let (mut keymap, mut keys) = next_run(self.current(), &mut chars);
            if keys.is_empty() {
                (keymap, keys) = next_run(self.emptied(), &mut chars);
            }
            if keys.is_empty() {
                return Err(Error::NoKeycode(Key::Char(first)));
            }
            let shift = shift_code(&keymap);
            self.upload(&mut connection, keymap)?;
            for (code, shifted) in keys {
                self.tap(&mut connection, code, shift.filter(|_| shifted))?;
            }
        }
        connection.roundtrip().map(drop)
    }
}

impl WaylandKeyboard {
    /// Counts the key as held before its events go out, so a failure halfway is undone.
    fn press(&mut self, connection: &mut Connection, key: Key) -> Result<()> {
        let wanted = keysym::keysym(key);
        let keymap = self
            .current()
            .with(wanted)
            .or_else(|| self.emptied().with(wanted))
            .ok_or(Error::NoKeycode(key))?;
        let (code, shifted) = keymap.key(wanted).ok_or(Error::NoKeycode(key))?;
        let shift = shift_code(&keymap).filter(|_| shifted && !self.shift_down());
        self.upload(connection, keymap)?;
        self.held.push(Held { key, code, shift });
        if let Some(shift) = shift {
            self.send_key(connection, shift, State::Pressed)?;
            connection.send(input::modifiers(self.keyboard, self.modifiers()))?;
        }
        self.send_key(connection, code, State::Pressed)
    }

    fn release(&mut self, connection: &mut Connection, key: Key) -> Result<()> {
        let Some(index) = self.held.iter().rposition(|held| held.key == key) else {
            return Ok(());
        };
        let held = self.held.remove(index);
        self.send_key(connection, held.code, State::Released)?;
        if let Some(shift) = held.shift {
            self.send_key(connection, shift, State::Released)?;
            connection.send(input::modifiers(self.keyboard, self.modifiers()))?;
        }
        Ok(())
    }

    /// Presses and releases the key, inside a press of `shift` unless Shift is down already.
    fn tap(&self, connection: &mut Connection, code: u32, shift: Option<u32>) -> Result<()> {
        let held = self.modifiers();
        let shift = shift.filter(|_| !self.shift_down());
        if let Some(shift) = shift {
            self.send_key(connection, shift, State::Pressed)?;
            connection.send(input::modifiers(self.keyboard, held | xkb::SHIFT_MASK))?;
        }
        self.send_key(connection, code, State::Pressed)?;
        self.send_key(connection, code, State::Released)?;
        if let Some(shift) = shift {
            self.send_key(connection, shift, State::Released)?;
            connection.send(input::modifiers(self.keyboard, held))?;
        }
        Ok(())
    }

    fn current(&self) -> Keymap {
        self.keymap.clone().unwrap_or_else(Keymap::us)
    }

    /// The keymap with the keys held now and a US keyboard's, for when the current one has no key
    /// left. `XWayland` drops a keymap without the US keys and gives its X11 apps its default one
    /// (seen with Xwayland 24.1 on sway 1.12).
    fn emptied(&self) -> Keymap {
        let held: Vec<u32> = self.held.iter().flat_map(Held::keysyms).collect();
        self.current().retain(&held).with_us()
    }

    /// A keymap that replaces another waits until X11 apps under `XWayland` have read the keys sent
    /// so far: such an app reads a key with the keymap it has when it gets to the key.
    fn upload(&mut self, connection: &mut Connection, keymap: Keymap) -> Result<()> {
        if self.keymap.as_ref() == Some(&keymap) {
            return Ok(());
        }
        if self.keymap.is_some() {
            connection.roundtrip()?;
            thread::sleep(timing::REMAP_SETTLE);
        }
        let text = keymap.text();
        let size = u32::try_from(text.len())
            .map_err(|_too_long| keymap_file(io::ErrorKind::FileTooLarge.into()))?;
        let mut file = letme_sys::memfd(c"letme-keymap").map_err(keymap_file)?;
        file.write_all(text.as_bytes()).map_err(keymap_file)?;
        connection.send_with_fd(input::keymap(self.keyboard, size), file.as_fd())?;
        self.keymap = Some(keymap);
        self.resend_modifiers(connection)
    }

    /// An app starts a new keymap with no modifiers, and the compositor sends them again only when
    /// they change: so they change to none, then back.
    fn resend_modifiers(&self, connection: &mut Connection) -> Result<()> {
        let held = self.modifiers();
        if held == 0 {
            return Ok(());
        }
        connection.send(input::modifiers(self.keyboard, 0))?;
        connection.send(input::modifiers(self.keyboard, held))
    }

    fn modifiers(&self) -> u32 {
        self.held
            .iter()
            .flat_map(Held::keysyms)
            .filter_map(xkb::modifier_mask)
            .fold(0, |mask, bit| mask | bit)
    }

    fn shift_down(&self) -> bool {
        self.modifiers() & xkb::SHIFT_MASK != 0
    }

    fn send_key(&self, connection: &mut Connection, code: u32, state: State) -> Result<()> {
        let time = letme_sys::monotonic_millis();
        connection.send(input::key(self.keyboard, time, code, state))
    }
}

impl Held {
    /// The keysyms the press put down: the key's, and Shift when `letme` pressed it too.
    fn keysyms(&self) -> impl Iterator<Item = u32> {
        let shift = self.shift.map(|_| keysym::SHIFT);
        iter::once(keysym::keysym(self.key)).chain(shift)
    }
}

/// Takes characters while a key is left for each: the keymap with their keys added, and each
/// key's code and whether it takes Shift.
fn next_run(mut keymap: Keymap, chars: &mut Peekable<Chars<'_>>) -> (Keymap, Vec<(u32, bool)>) {
    let mut keys = Vec::new();
    while let Some(&char) = chars.peek() {
        let wanted = char_keysym(char);
        let Some(next) = keymap.with(wanted) else {
            break;
        };
        let Some(key) = next.key(wanted) else {
            break;
        };
        keymap = next;
        keys.push(key);
        chars.next();
    }
    (keymap, keys)
}

fn shift_code(keymap: &Keymap) -> Option<u32> {
    keymap.key(keysym::SHIFT).map(|(code, _)| code)
}

fn keymap_file(error: io::Error) -> Error {
    Error::Protocol(ProtocolError::caused_by(
        "the system would not hold the keymap for the compositor",
        error,
    ))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::fake_server::{self, Request};
    use super::*;
    use crate::Modifier;

    const MANAGER: u32 = 3;
    const SEAT: u32 = 4;

    fn keyboard() -> (WaylandKeyboard, fake_server::Log) {
        let (connection, log) = fake_server::serve();
        let shared = Arc::new(std::sync::Mutex::new(connection));
        (WaylandKeyboard::new(shared, MANAGER, SEAT).unwrap(), log)
    }

    /// Each key event the keyboard sent: evdev code and whether it was a press.
    fn keys(requests: &[Request], keyboard: u32) -> Vec<(u32, bool)> {
        requests
            .iter()
            .filter(|request| request.object == keyboard && request.opcode == 1)
            .map(|request| (request.word(1), request.word(2) == 1))
            .collect()
    }

    /// Each modifier mask the keyboard sent.
    fn masks(requests: &[Request], keyboard: u32) -> Vec<u32> {
        requests
            .iter()
            .filter(|request| request.object == keyboard && request.opcode == 2)
            .map(|request| request.word(0))
            .collect()
    }

    #[test]
    fn text_goes_on_keys_of_its_own_keymap() {
        let (mut keyboard, log) = keyboard();
        keyboard.type_text("aé").unwrap();
        let files = log.files();
        assert_eq!(files.len(), 1);
        let (eacute, _) = keyboard.keymap.as_ref().unwrap().key(0xe9).unwrap();
        assert!(files[0].contains(&format!("key <K{eacute}> {{ [ 0x000000e9 ] }};")));
        let typed = keys(&log.requests(), keyboard.keyboard);
        assert_eq!(
            typed,
            [(30, true), (30, false), (eacute, true), (eacute, false)]
        );
    }

    #[test]
    fn the_keymap_goes_out_again_only_when_it_gains_a_key() {
        let (mut keyboard, log) = keyboard();
        keyboard.type_text("Hello, world!").unwrap();
        keyboard.type_text("é").unwrap();
        keyboard.type_text("éa").unwrap();
        assert_eq!(log.files().len(), 2);
    }

    #[test]
    fn only_a_keymap_that_replaces_another_waits_for_the_apps() {
        let (mut keyboard, _log) = keyboard();
        let first = Instant::now();
        keyboard.type_text("é").unwrap();
        assert!(first.elapsed() < timing::REMAP_SETTLE);
        let replacing = Instant::now();
        keyboard.type_text("ñ").unwrap();
        assert!(replacing.elapsed() >= timing::REMAP_SETTLE);
    }

    #[test]
    fn the_keymap_after_a_full_one_has_the_us_keys() {
        let (mut keyboard, _log) = keyboard();
        let many: String = (0x100..0x100 + 300).filter_map(char::from_u32).collect();
        keyboard.type_text(&many).unwrap();
        let keymap = keyboard.keymap.as_ref().unwrap();
        assert_eq!(keymap.key(0x61), Some((30, false)));
        assert_eq!(keymap.key(keysym::SHIFT), Some((42, false)));
    }

    #[test]
    fn a_new_keymap_under_a_held_modifier_sends_the_modifiers_again() {
        let (mut keyboard, log) = keyboard();
        let control = Key::Modifier(Modifier::Control);
        keyboard.key(control, Direction::Press).unwrap();
        keyboard.key(Key::Char('é'), Direction::Press).unwrap();
        assert_eq!(masks(&log.requests(), keyboard.keyboard), [4, 0, 4]);
    }

    #[test]
    fn a_held_key_keeps_its_code_when_the_keymap_fills_up() {
        let (mut keyboard, log) = keyboard();
        let control = Key::Modifier(Modifier::Control);
        keyboard.key(control, Direction::Press).unwrap();
        let many: String = (0x100..0x100 + 300).filter_map(char::from_u32).collect();
        keyboard.type_text(&many).unwrap();
        keyboard.key(control, Direction::Release).unwrap();
        let typed = keys(&log.requests(), keyboard.keyboard);
        assert_eq!(typed.first(), Some(&(29, true)));
        assert_eq!(typed.last(), Some(&(29, false)));
        assert_eq!(typed.len(), 2 + 2 * 300);
    }

    #[test]
    fn a_modifier_sets_the_modifier_mask_until_its_release() {
        let (mut keyboard, log) = keyboard();
        let control = Key::Modifier(Modifier::Control);
        let shift = Key::Modifier(Modifier::Shift);
        keyboard.key(control, Direction::Press).unwrap();
        keyboard.key(shift, Direction::Press).unwrap();
        keyboard.key(shift, Direction::Release).unwrap();
        keyboard.key(control, Direction::Release).unwrap();
        assert_eq!(masks(&log.requests(), keyboard.keyboard), [4, 5, 4, 0]);
    }

    #[test]
    fn a_shifted_character_is_pressed_with_shift() {
        let (mut keyboard, log) = keyboard();
        keyboard.key(Key::Char('!'), Direction::Press).unwrap();
        keyboard.key(Key::Char('!'), Direction::Release).unwrap();
        let requests = log.requests();
        let pressed = keys(&requests, keyboard.keyboard);
        assert_eq!(pressed, [(42, true), (2, true), (2, false), (42, false)]);
        assert_eq!(masks(&requests, keyboard.keyboard), [1, 0]);
    }

    #[test]
    fn a_shifted_character_is_typed_with_shift() {
        let (mut keyboard, log) = keyboard();
        keyboard.type_text("aA").unwrap();
        let requests = log.requests();
        let typed = keys(&requests, keyboard.keyboard);
        let expected = [
            (30, true),
            (30, false),
            (42, true),
            (30, true),
            (30, false),
            (42, false),
        ];
        assert_eq!(typed, expected);
        assert_eq!(masks(&requests, keyboard.keyboard), [1, 0]);
    }

    #[test]
    fn a_held_shift_is_not_pressed_again() {
        let (mut keyboard, log) = keyboard();
        let shift = Key::Modifier(Modifier::Shift);
        keyboard.key(shift, Direction::Press).unwrap();
        keyboard.type_text("!").unwrap();
        keyboard.key(Key::Char('@'), Direction::Press).unwrap();
        let requests = log.requests();
        let pressed = keys(&requests, keyboard.keyboard);
        assert_eq!(pressed, [(42, true), (2, true), (2, false), (3, true)]);
        assert_eq!(masks(&requests, keyboard.keyboard), [1]);
    }

    #[test]
    fn releasing_a_key_never_pressed_sends_nothing() {
        let (mut keyboard, log) = keyboard();
        keyboard.key(Key::Char('x'), Direction::Release).unwrap();
        assert!(keys(&log.requests(), keyboard.keyboard).is_empty());
    }
}
