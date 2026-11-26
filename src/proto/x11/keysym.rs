//! Keysyms: the X11 names for what a key produces, from `<X11/keysymdef.h>`.

use crate::{Key, Modifier, Named};

pub(crate) const SHIFT: u32 = 0xffe1;

/// Latin-1 characters are their own keysym; every other character has a Unicode keysym. A
/// layout can name a character by an older keysym instead (`Cyrillic_ef` for `ф`), which this
/// does not give: such a character goes on a spare keycode.
pub(crate) fn char_keysym(char: char) -> u32 {
    let code = u32::from(char);
    if matches!(char, ' '..='~' | '\u{a0}'..='\u{ff}') {
        code
    } else {
        0x0100_0000 | code
    }
}

pub(crate) fn keysym(key: Key) -> u32 {
    match key {
        Key::Char(char) => char_keysym(char),
        Key::Named(named) => named_keysym(named),
        Key::Modifier(modifier) => match modifier {
            Modifier::Shift => SHIFT,
            Modifier::Control => 0xffe3,
            Modifier::Alt => 0xffe9,
            Modifier::Super => 0xffeb,
        },
    }
}

fn named_keysym(named: Named) -> u32 {
    match named {
        Named::Enter => 0xff0d,
        Named::Tab => 0xff09,
        Named::Escape => 0xff1b,
        Named::Backspace => 0xff08,
        Named::Delete => 0xffff,
        Named::Insert => 0xff63,
        Named::Home => 0xff50,
        Named::End => 0xff57,
        Named::PageUp => 0xff55,
        Named::PageDown => 0xff56,
        Named::Left => 0xff51,
        Named::Up => 0xff52,
        Named::Right => 0xff53,
        Named::Down => 0xff54,
        Named::Function(function) => 0xffbd_u32.saturating_add(u32::from(function.number())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FunctionKey;

    #[test]
    fn latin_1_is_its_own_keysym_and_the_rest_is_unicode() {
        assert_eq!(char_keysym('a'), 0x61);
        assert_eq!(char_keysym('é'), 0xe9);
        assert_eq!(char_keysym('€'), 0x0100_20ac);
        assert_eq!(char_keysym('🎉'), 0x0101_f389);
    }

    #[test]
    fn function_keys_count_from_f1() {
        let f1 = Key::Named(Named::Function(FunctionKey::new(1).unwrap()));
        let f24 = Key::Named(Named::Function(FunctionKey::new(24).unwrap()));
        assert_eq!(keysym(f1), 0xffbe);
        assert_eq!(keysym(f24), 0xffd5);
    }
}
