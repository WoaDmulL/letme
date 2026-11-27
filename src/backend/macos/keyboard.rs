use std::io;

use super::{Shared, refused, require};
use crate::backend::{Direction, Keyboard};
use crate::{Error, FunctionKey, Key, Modifier, Named, ProtocolError, Result};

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

/// F1 to F20 in order. macOS has no F21 to F24.
const FUNCTION_KEYS: [u16; 20] = [
    0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F, 0x69, 0x6B, 0x71, 0x6A,
    0x40, 0x4F, 0x50, 0x5A,
];

const SECURE_INPUT: &str = "Secure Input is on, and macOS drops typed keys until the app that \
    turned it on (a password field, or a terminal's Secure Keyboard Entry) turns it off";

/// Keys as CoreGraphics key events. [`Key::Char`] presses the key that types the character on
/// the US layout. Apps match a shortcut by the character the active layout gives that key, so on
/// AZERTY `kVK_ANSI_Q` with Command is Command+A. [`Keyboard::type_text`] sends each character in
/// its event instead, so it types any character on any layout.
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
            refuse_secure_input()?;
        }
        self.post(key, direction, letme_sys::post_key)
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        require(&self.permission)?;
        refuse_secure_input()?;
        for character in text.chars() {
            letme_sys::post_character(character).map_err(refused)?;
        }
        Ok(())
    }
}

impl MacosKeyboard {
    /// Holds or releases a modifier only once `send` posted its event, so a key that failed does
    /// not stay in the flags of later events.
    fn post(
        &mut self,
        key: Key,
        direction: Direction,
        send: impl FnOnce(u16, letme_sys::Direction, u64) -> io::Result<()>,
    ) -> Result<()> {
        let (keycode, shifted) = keycode(key).ok_or(Error::NoKeycode(key))?;
        let flags = held(self.flags, key, direction);
        let event_flags = if shifted { flags | SHIFT_FLAG } else { flags };
        send(keycode, super::direction(direction), event_flags).map_err(refused)?;
        self.flags = flags;
        Ok(())
    }
}

fn refuse_secure_input() -> Result<()> {
    if letme_sys::secure_input_enabled() {
        return Err(Error::Protocol(ProtocolError::new(SECURE_INPUT)));
    }
    Ok(())
}

/// The virtual key code for `key`, and whether it needs Shift.
fn keycode(key: Key) -> Option<(u16, bool)> {
    match key {
        Key::Char(character) => character_key(character),
        Key::Named(named) => named_key(named).map(|keycode| (keycode, false)),
        Key::Modifier(modifier) => Some((modifier_key(modifier), false)),
    }
}

fn character_key(character: char) -> Option<(u16, bool)> {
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

    const V: u16 = 0x09;
    const COMMAND: u16 = 0x37;

    fn function(number: u8) -> Key {
        Key::Named(Named::Function(FunctionKey::new(number).unwrap()))
    }

    #[test]
    fn a_letter_is_the_us_key_and_its_capital_adds_shift() {
        assert_eq!(keycode(Key::Char('v')), Some((V, false)));
        assert_eq!(keycode(Key::Char('V')), Some((V, true)));
    }

    #[test]
    fn a_shifted_character_is_its_key_with_shift() {
        assert_eq!(keycode(Key::Char('1')), Some((0x12, false)));
        assert_eq!(keycode(Key::Char('!')), Some((0x12, true)));
        assert_eq!(keycode(Key::Char(' ')), Some((0x31, false)));
    }

    #[test]
    fn a_character_off_the_us_layout_has_no_key() {
        assert_eq!(keycode(Key::Char('é')), None);
    }

    #[test]
    fn function_keys_stop_at_f20() {
        assert_eq!(keycode(function(1)), Some((0x7A, false)));
        assert_eq!(keycode(function(20)), Some((0x5A, false)));
        assert_eq!(keycode(function(21)), None);
    }

    #[test]
    fn the_paste_combo_is_command_and_the_v_key() {
        let combo = paste_combo();
        let keys: Vec<Option<(u16, bool)>> = combo
            .modifiers()
            .iter()
            .map(|&modifier| keycode(Key::Modifier(modifier)))
            .chain([keycode(combo.key())])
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
        let command = Key::Modifier(Modifier::Super);
        let refused = keyboard.post(command, Direction::Press, |_, _, _| {
            Err(io::Error::other("no event"))
        });
        assert!(refused.is_err());
        let mut sent = None;
        keyboard
            .post(Key::Char('v'), Direction::Press, |keycode, _, flags| {
                sent = Some((keycode, flags));
                Ok(())
            })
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
