use std::collections::HashMap;
use std::io;

use super::{Shared, refused, require};
use crate::backend::{Direction, Keyboard};
use crate::{Blocked, Error, FunctionKey, Key, Modifier, Named, Result};

// `CGEventFlags` for each modifier (`CGEventTypes.h`).
const SHIFT_FLAG: u64 = 0x0002_0000;
const CONTROL_FLAG: u64 = 0x0004_0000;
const OPTION_FLAG: u64 = 0x0008_0000;
const COMMAND_FLAG: u64 = 0x0010_0000;

/// The keys of the US layout (`kVK_ANSI_*` in `Events.h`), with the character each types alone
/// and with Shift.
const US_KEYS: [(char, char, u16); 48] = [
    ('a', 'A', 0x00),
    ('s', 'S', 0x01),
    ('d', 'D', 0x02),
    ('f', 'F', 0x03),
    ('h', 'H', 0x04),
    ('g', 'G', 0x05),
    ('z', 'Z', 0x06),
    ('x', 'X', 0x07),
    ('c', 'C', 0x08),
    ('v', 'V', 0x09),
    ('b', 'B', 0x0B),
    ('q', 'Q', 0x0C),
    ('w', 'W', 0x0D),
    ('e', 'E', 0x0E),
    ('r', 'R', 0x0F),
    ('y', 'Y', 0x10),
    ('t', 'T', 0x11),
    ('1', '!', 0x12),
    ('2', '@', 0x13),
    ('3', '#', 0x14),
    ('4', '$', 0x15),
    ('6', '^', 0x16),
    ('5', '%', 0x17),
    ('=', '+', 0x18),
    ('9', '(', 0x19),
    ('7', '&', 0x1A),
    ('-', '_', 0x1B),
    ('8', '*', 0x1C),
    ('0', ')', 0x1D),
    (']', '}', 0x1E),
    ('o', 'O', 0x1F),
    ('u', 'U', 0x20),
    ('[', '{', 0x21),
    ('i', 'I', 0x22),
    ('p', 'P', 0x23),
    ('l', 'L', 0x25),
    ('j', 'J', 0x26),
    ('\'', '"', 0x27),
    ('k', 'K', 0x28),
    (';', ':', 0x29),
    ('\\', '|', 0x2A),
    (',', '<', 0x2B),
    ('/', '?', 0x2C),
    ('n', 'N', 0x2D),
    ('m', 'M', 0x2E),
    ('.', '>', 0x2F),
    ('`', '~', 0x32),
    (' ', ' ', 0x31),
];

/// The keys of the number pad (`kVK_ANSI_Keypad*`, `kVK_JIS_KeypadComma`). A character is the
/// main key that types it, even with Shift: on AZERTY, `1` is Shift and the `&` key.
const KEYPAD_KEYS: [u16; 19] = [
    0x41, 0x43, 0x45, 0x47, 0x4B, 0x4C, 0x4E, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
    0x5B, 0x5C, 0x5F,
];

/// F1 to F20 in order. macOS has no F21 to F24.
const FUNCTION_KEYS: [u16; 20] = [
    0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A,
    0x40, 0x4F, 0x50, 0x5A,
];

/// Each character a layout types, with its key and whether it needs Shift.
type LayoutKeys = HashMap<char, (u16, bool)>;

/// Keys as CoreGraphics key events. [`Key::Char`] presses the key that types the character on
/// the selected layout. With Command held, it is the key that types the character with Command,
/// since apps match the shortcut by that: "Dvorak – QWERTY ⌘" types QWERTY then. A layout without
/// every ASCII letter (Cyrillic, Greek) gives the US keys instead, which apps read as their Latin
/// letters. So does a layout `letme` cannot read: in an app, every layout off its main thread.
/// [`Keyboard::type_text`] sends each character in its event instead, so it types any character on
/// any layout.
pub(crate) struct MacosKeyboard {
    permission: Shared,
    /// The modifiers [`Keyboard::key`] holds down. Every key event carries them, because the
    /// system does not add posted modifiers to later events.
    flags: u64,
}

impl MacosKeyboard {
    pub(crate) fn new(permission: Shared) -> Self {
        Self {
            permission,
            flags: 0,
        }
    }
}

impl Keyboard for MacosKeyboard {
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        require(&self.permission)?;
        if direction == Direction::Press {
            refuse_secure_input(letme_sys::secure_input_enabled)?;
        }
        self.post(key, direction, selected_layout_keys, letme_sys::post_key)
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        require(&self.permission)?;
        refuse_secure_input(letme_sys::secure_input_enabled)?;
        for character in text.chars() {
            letme_sys::post_character(character).map_err(refused)?;
        }
        Ok(())
    }

    /// Caps Lock has a flag too, but it does not change what `letme` posts.
    fn modifiers_held(&mut self) -> Result<bool> {
        let modifiers = SHIFT_FLAG | CONTROL_FLAG | OPTION_FLAG | COMMAND_FLAG;
        Ok(letme_sys::modifier_flags() & modifiers != 0)
    }
}

impl MacosKeyboard {
    /// Holds or releases a modifier only once `send` posted its event, so a key that failed does
    /// not stay in the flags of later events. `layout` reads the keys of the layout, as they type
    /// with Command held when it is passed `true`.
    fn post(
        &mut self,
        key: Key,
        direction: Direction,
        layout: impl FnOnce(bool) -> Option<LayoutKeys>,
        send: impl FnOnce(u16, letme_sys::Direction, u64) -> io::Result<()>,
    ) -> Result<()> {
        let command = self.flags & COMMAND_FLAG != 0;
        let (keycode, shifted) = keycode(key, || layout(command)).ok_or(Error::NoKeycode(key))?;
        let flags = held(self.flags, key, direction);
        let event_flags = if shifted { flags | SHIFT_FLAG } else { flags };
        send(keycode, super::direction(direction), event_flags).map_err(refused)?;
        self.flags = flags;
        Ok(())
    }
}

fn refuse_secure_input(enabled: impl FnOnce() -> bool) -> Result<()> {
    if enabled() {
        return Err(Error::Blocked(Blocked::SecureInput));
    }
    Ok(())
}

fn selected_layout_keys(command: bool) -> Option<LayoutKeys> {
    let layout = letme_sys::Layout::current()?;
    layout_keys(|keycode, flags| layout.character(keycode, flags), command)
}

/// The keys of the layout `translate` reads, as they type with Command held when `command`, alone
/// and with Shift. A key that types a character alone beats one that needs Shift for it. `None`
/// unless the layout types every ASCII letter.
fn layout_keys(translate: impl Fn(u16, u64) -> Option<char>, command: bool) -> Option<LayoutKeys> {
    let modifiers = if command { COMMAND_FLAG } else { 0 };
    let mut keys = LayoutKeys::new();
    for shifted in [false, true] {
        let flags = if shifted {
            modifiers | SHIFT_FLAG
        } else {
            modifiers
        };
        for keycode in (0..128).filter(|keycode| !KEYPAD_KEYS.contains(keycode)) {
            let typed = translate(keycode, flags).filter(|character| !character.is_control());
            if let Some(character) = typed {
                keys.entry(character).or_insert((keycode, shifted));
            }
        }
    }
    ('a'..='z')
        .all(|letter| keys.contains_key(&letter))
        .then_some(keys)
}

/// The virtual key code for `key`, and whether it needs Shift. `layout` gives the keys of the
/// layout, or `None` for the US keys.
fn keycode(key: Key, layout: impl FnOnce() -> Option<LayoutKeys>) -> Option<(u16, bool)> {
    match key {
        Key::Char(character) => match layout() {
            Some(keys) => keys.get(&character).copied(),
            None => us_key(character),
        },
        Key::Named(named) => named_key(named).map(|keycode| (keycode, false)),
        Key::Modifier(modifier) => Some((modifier_key(modifier), false)),
    }
}

fn us_key(character: char) -> Option<(u16, bool)> {
    for (alone, shifted, keycode) in US_KEYS {
        if character == alone {
            return Some((keycode, false));
        }
        if character == shifted {
            return Some((keycode, true));
        }
    }
    None
}

fn named_key(named: Named) -> Option<u16> {
    let keycode = match named {
        Named::Enter => 0x24,
        Named::Tab => 0x30,
        Named::Escape => 0x35,
        Named::Backspace => 0x33,
        Named::Delete => 0x75,
        // Mac keyboards have Help where PC keyboards have Insert.
        Named::Insert => 0x72,
        Named::Home => 0x73,
        Named::End => 0x77,
        Named::PageUp => 0x74,
        Named::PageDown => 0x79,
        Named::Left => 0x7B,
        Named::Right => 0x7C,
        Named::Down => 0x7D,
        Named::Up => 0x7E,
        Named::Function(function) => return function_key(function),
    };
    Some(keycode)
}

fn function_key(function: FunctionKey) -> Option<u16> {
    let index = usize::from(function.number()).checked_sub(1)?;
    FUNCTION_KEYS.get(index).copied()
}

fn modifier_key(modifier: Modifier) -> u16 {
    match modifier {
        Modifier::Shift => 0x38,
        Modifier::Control => 0x3B,
        Modifier::Alt => 0x3A,
        Modifier::Super => 0x37,
    }
}

fn held(flags: u64, key: Key, direction: Direction) -> u64 {
    let Key::Modifier(modifier) = key else {
        return flags;
    };
    match direction {
        Direction::Press => flags | flag(modifier),
        Direction::Release => flags & !flag(modifier),
    }
}

fn flag(modifier: Modifier) -> u64 {
    match modifier {
        Modifier::Shift => SHIFT_FLAG,
        Modifier::Control => CONTROL_FLAG,
        Modifier::Alt => OPTION_FLAG,
        Modifier::Super => COMMAND_FLAG,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::Trust;
    use super::*;
    use crate::backend::paste_combo;

    const ANSI_A: u16 = 0x00;
    const ANSI_Z: u16 = 0x06;
    const V: u16 = 0x09;
    const ANSI_Q: u16 = 0x0C;
    const ANSI_W: u16 = 0x0D;
    const ANSI_Y: u16 = 0x10;
    const ANSI_1: u16 = 0x12;
    const ANSI_PERIOD: u16 = 0x2F;
    const KEYPAD_1: u16 = 0x53;
    const COMMAND: u16 = 0x37;
    const COMMAND_KEY: Key = Key::Modifier(Modifier::Super);

    /// The letters and punctuation of the US keys, in an order the fake layouts below follow.
    const QWERTY: &str = "qwertyuiopasdfghjkl;zxcvbnm,./";

    type Translate = fn(u16, u64) -> Option<char>;

    fn function(number: u8) -> Key {
        Key::Named(Named::Function(FunctionKey::new(number).unwrap()))
    }

    fn unread() -> Option<LayoutKeys> {
        None
    }

    /// What `post` sends for each key, pressed in turn on the layout `translate` reads.
    fn pressed(translate: Translate, keys: &[Key]) -> Vec<(u16, u64)> {
        let mut keyboard = MacosKeyboard::new(Arc::new(Mutex::new(Trust::default())));
        let mut events = Vec::new();
        for &key in keys {
            let layout = |command| layout_keys(translate, command);
            let send = |keycode, _, flags| {
                events.push((keycode, flags));
                Ok(())
            };
            keyboard.post(key, Direction::Press, layout, send).unwrap();
        }
        events
    }

    /// A fake layout on the US keys: the key that types a character of `from` on the US layout
    /// types the one at the same place in `to`, and its capital with Shift.
    fn retyped(from: &str, to: &str, keycode: u16, flags: u64) -> Option<char> {
        let &(alone, shifted, _) = US_KEYS.iter().find(|&&(_, _, code)| code == keycode)?;
        let shift = flags & SHIFT_FLAG != 0;
        let Some(place) = from.chars().position(|character| character == alone) else {
            return Some(if shift { shifted } else { alone });
        };
        let typed = to.chars().nth(place)?;
        if shift {
            typed.to_uppercase().next()
        } else {
            Some(typed)
        }
    }

    fn us(keycode: u16, flags: u64) -> Option<char> {
        retyped("", "", keycode, flags)
    }

    /// Part of French AZERTY: A and Q swap, Z and W swap, `1` is Shift and the `&` key, and the
    /// keypad types `1` alone.
    fn azerty(keycode: u16, flags: u64) -> Option<char> {
        let (alone, shifted) = match keycode {
            ANSI_A => ('q', 'Q'),
            ANSI_Q => ('a', 'A'),
            ANSI_Z => ('w', 'W'),
            ANSI_W => ('z', 'Z'),
            ANSI_1 => ('&', '1'),
            KEYPAD_1 => ('1', '1'),
            _ => return us(keycode, flags),
        };
        Some(if flags & SHIFT_FLAG != 0 {
            shifted
        } else {
            alone
        })
    }

    /// German: Y and Z swap, and `ü` is where US has `[`, which no key types alone.
    fn german(keycode: u16, flags: u64) -> Option<char> {
        retyped("yz[", "zyü", keycode, flags)
    }

    fn dvorak(keycode: u16, flags: u64) -> Option<char> {
        retyped(QWERTY, "',.pyfgcrlaoeuidhtns;qjkxbmwvz", keycode, flags)
    }

    /// "Dvorak – QWERTY ⌘": Dvorak, and QWERTY while Command is held.
    fn dvorak_qwerty_command(keycode: u16, flags: u64) -> Option<char> {
        if flags & COMMAND_FLAG != 0 {
            us(keycode, flags)
        } else {
            dvorak(keycode, flags)
        }
    }

    /// Russian, with Command held too.
    fn cyrillic(keycode: u16, flags: u64) -> Option<char> {
        retyped(QWERTY, "йцукенгшщзфывапролджячсмитьбю.", keycode, flags)
    }

    #[test]
    fn without_a_layout_a_letter_is_the_us_key_and_its_capital_adds_shift() {
        assert_eq!(keycode(Key::Char('v'), unread), Some((V, false)));
        assert_eq!(keycode(Key::Char('V'), unread), Some((V, true)));
    }

    #[test]
    fn a_shifted_character_is_its_key_with_shift() {
        assert_eq!(keycode(Key::Char('1'), unread), Some((ANSI_1, false)));
        assert_eq!(keycode(Key::Char('!'), unread), Some((ANSI_1, true)));
        assert_eq!(keycode(Key::Char(' '), unread), Some((0x31, false)));
    }

    #[test]
    fn a_character_off_the_us_layout_has_no_key() {
        assert_eq!(keycode(Key::Char('é'), unread), None);
    }

    #[test]
    fn the_us_layout_gives_the_us_keys() {
        let keys = layout_keys(us, false).unwrap();
        for (alone, shifted, keycode) in US_KEYS {
            assert_eq!(keys.get(&alone), Some(&(keycode, false)), "{alone}");
            if shifted != alone {
                assert_eq!(keys.get(&shifted), Some(&(keycode, true)), "{shifted}");
            }
        }
    }

    #[test]
    fn on_azerty_command_a_presses_the_key_that_types_a_not_q() {
        let keys = layout_keys(azerty, false).unwrap();
        assert_eq!(keys.get(&'q'), Some(&(ANSI_A, false)));
        assert_eq!(keys.get(&'A'), Some(&(ANSI_Q, true)));
        assert_eq!(
            pressed(azerty, &[COMMAND_KEY, Key::Char('a')]),
            [(COMMAND, COMMAND_FLAG), (ANSI_Q, COMMAND_FLAG)]
        );
    }

    #[test]
    fn a_digit_that_needs_shift_on_the_main_keys_is_not_a_keypad_key() {
        let keys = layout_keys(azerty, false).unwrap();
        assert_eq!(keys.get(&'1'), Some(&(ANSI_1, true)));
    }

    #[test]
    fn on_a_german_layout_command_z_presses_the_key_that_types_z() {
        assert_eq!(
            pressed(german, &[COMMAND_KEY, Key::Char('z')]),
            [(COMMAND, COMMAND_FLAG), (ANSI_Y, COMMAND_FLAG)]
        );
    }

    #[test]
    fn a_character_no_key_of_the_layout_types_has_no_key() {
        let mut keyboard = MacosKeyboard::new(Arc::new(Mutex::new(Trust::default())));
        let layout = |command| layout_keys(german, command);
        let missing = keyboard.post(Key::Char('['), Direction::Press, layout, |_, _, _| Ok(()));
        assert!(matches!(missing, Err(Error::NoKeycode(Key::Char('[')))));
    }

    #[test]
    fn on_dvorak_the_paste_combo_presses_the_key_that_types_v() {
        let combo = paste_combo();
        let modifiers = combo
            .modifiers()
            .iter()
            .map(|&modifier| Key::Modifier(modifier));
        let keys: Vec<Key> = modifiers.chain([combo.key()]).collect();
        assert_eq!(
            pressed(dvorak, &keys),
            [(COMMAND, COMMAND_FLAG), (ANSI_PERIOD, COMMAND_FLAG)]
        );
    }

    #[test]
    fn on_dvorak_qwerty_command_a_shortcut_takes_the_qwerty_key() {
        assert_eq!(
            pressed(dvorak_qwerty_command, &[Key::Char('v')]),
            [(ANSI_PERIOD, 0)]
        );
        assert_eq!(
            pressed(dvorak_qwerty_command, &[COMMAND_KEY, Key::Char('v')]),
            [(COMMAND, COMMAND_FLAG), (V, COMMAND_FLAG)]
        );
    }

    #[test]
    fn on_a_cyrillic_layout_a_latin_letter_is_its_us_key() {
        assert_eq!(layout_keys(cyrillic, false), None);
        assert_eq!(pressed(cyrillic, &[Key::Char('v')]), [(V, 0)]);
        assert_eq!(
            pressed(cyrillic, &[COMMAND_KEY, Key::Char('v')]),
            [(COMMAND, COMMAND_FLAG), (V, COMMAND_FLAG)]
        );
    }

    #[test]
    fn secure_input_blocks_the_keys_until_it_is_off() {
        let blocked = refuse_secure_input(|| true);
        assert!(
            matches!(blocked, Err(Error::Blocked(Blocked::SecureInput))),
            "{blocked:?}"
        );
        assert!(refuse_secure_input(|| false).is_ok());
    }

    #[test]
    fn function_keys_stop_at_f20() {
        assert_eq!(keycode(function(1), unread), Some((0x7A, false)));
        assert_eq!(keycode(function(20), unread), Some((0x5A, false)));
        assert_eq!(keycode(function(21), unread), None);
    }

    #[test]
    fn the_paste_combo_is_command_and_the_v_key() {
        let combo = paste_combo();
        let keys: Vec<Option<(u16, bool)>> = combo
            .modifiers()
            .iter()
            .map(|&modifier| keycode(Key::Modifier(modifier), unread))
            .chain([keycode(combo.key(), unread)])
            .collect();
        assert_eq!(keys, [Some((COMMAND, false)), Some((V, false))]);
    }

    #[test]
    fn a_modifier_stays_in_the_flags_until_it_is_released() {
        let command = Key::Modifier(Modifier::Super);
        let shift = Key::Modifier(Modifier::Shift);
        let flags = held(0, command, Direction::Press);
        let flags = held(flags, shift, Direction::Press);
        assert_eq!(
            held(flags, Key::Char('v'), Direction::Press),
            COMMAND_FLAG | SHIFT_FLAG
        );
        assert_eq!(held(flags, shift, Direction::Release), COMMAND_FLAG);
    }

    #[test]
    fn a_modifier_whose_press_failed_stays_out_of_later_events() {
        let mut keyboard = MacosKeyboard::new(Arc::new(Mutex::new(Trust::default())));
        let refused = keyboard.post(
            COMMAND_KEY,
            Direction::Press,
            |_| None,
            |_, _, _| Err(io::Error::other("no event")),
        );
        assert!(refused.is_err());
        let mut sent = None;
        keyboard
            .post(
                Key::Char('v'),
                Direction::Press,
                |_| None,
                |keycode, _, flags| {
                    sent = Some((keycode, flags));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(sent, Some((V, 0)));
    }

    #[test]
    fn no_key_appears_in_two_us_rows() {
        let mut keycodes: Vec<u16> = US_KEYS.iter().map(|&(_, _, keycode)| keycode).collect();
        keycodes.sort_unstable();
        keycodes.dedup();
        assert_eq!(keycodes.len(), US_KEYS.len());
    }
}
