//! Keysyms: what a key produces, from `<X11/keysymdef.h>`.

use crate::{Key, Modifier, Named};

pub(crate) const SHIFT: u32 = 0xffe1;
pub(crate) const CONTROL: u32 = 0xffe3;
pub(crate) const ALT: u32 = 0xffe9;
pub(crate) const SUPER: u32 = 0xffeb;

pub(crate) const BACKSPACE: u32 = 0xff08;
pub(crate) const TAB: u32 = 0xff09;
pub(crate) const ENTER: u32 = 0xff0d;
pub(crate) const ESCAPE: u32 = 0xff1b;
pub(crate) const HOME: u32 = 0xff50;
pub(crate) const LEFT: u32 = 0xff51;
pub(crate) const UP: u32 = 0xff52;
pub(crate) const RIGHT: u32 = 0xff53;
pub(crate) const DOWN: u32 = 0xff54;
pub(crate) const PAGE_UP: u32 = 0xff55;
pub(crate) const PAGE_DOWN: u32 = 0xff56;
pub(crate) const END: u32 = 0xff57;
pub(crate) const INSERT: u32 = 0xff63;
pub(crate) const DELETE: u32 = 0xffff;
/// F2 to F24 follow it.
pub(crate) const F1: u32 = 0xffbe;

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
            Modifier::Control => CONTROL,
            Modifier::Alt => ALT,
            Modifier::Super => SUPER,
        },
    }
}

fn named_keysym(named: Named) -> u32 {
    match named {
        Named::Enter => ENTER,
        Named::Tab => TAB,
        Named::Escape => ESCAPE,
        Named::Backspace => BACKSPACE,
        Named::Delete => DELETE,
        Named::Insert => INSERT,
        Named::Home => HOME,
        Named::End => END,
        Named::PageUp => PAGE_UP,
        Named::PageDown => PAGE_DOWN,
        Named::Left => LEFT,
        Named::Up => UP,
        Named::Right => RIGHT,
        Named::Down => DOWN,
        Named::Function(function) => {
            let after_f1 = u32::from(function.number()).saturating_sub(1);
            F1.saturating_add(after_f1)
        }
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
