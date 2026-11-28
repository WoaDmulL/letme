//! Keysyms: what a key produces, from `<X11/keysymdef.h>`.

mod legacy;
mod names;

use std::iter;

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

/// Printable Latin-1 characters are their own keysym; every other character has a Unicode keysym.
pub(crate) fn char_keysym(char: char) -> u32 {
    let code = u32::from(char);
    if matches!(char, ' '..='~' | '\u{a0}'..='\u{ff}') {
        code
    } else {
        0x0100_0000 | code
    }
}

/// Each keysym a layout can name `char` by: [`char_keysym`], then the older keysym some
/// characters have (`Cyrillic_ef` for `ф`, `EuroSign` for `€`), which X11 layouts use.
pub(crate) fn char_keysyms(char: char) -> impl Iterator<Item = u32> {
    let older = legacy::LEGACY
        .binary_search_by_key(&char, |&(legacy, _)| legacy)
        .ok()
        .and_then(|index| legacy::LEGACY.get(index))
        .map(|&(_, keysym)| keysym);
    iter::once(char_keysym(char)).chain(older)
}

/// The character `keysym` types, the reverse of [`char_keysyms`].
pub(crate) fn keysym_char(keysym: u32) -> Option<char> {
    match keysym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym),
        0x0100_0000..=0x0110_ffff => char::from_u32(keysym & 0x00ff_ffff),
        _ => legacy::LEGACY
            .iter()
            .find(|&&(_, legacy)| legacy == keysym)
            .map(|&(char, _)| char),
    }
}

/// The keysym an XKB keymap names `name`: a keysym's name, or `U` and a code point in hex, which
/// libxkbcommon reads as the Unicode keysym, or the Latin-1 one below U+0100.
pub(crate) fn keysym_from_name(name: &str) -> Option<u32> {
    if let Ok(index) = names::NAMES.binary_search_by_key(&name, |&(known, _)| known) {
        return names::NAMES.get(index).map(|&(_, keysym)| keysym);
    }
    let hex = name
        .strip_prefix('U')
        .filter(|hex| !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
    match u32::from_str_radix(hex, 16).ok()? {
        code @ (0x20..=0x7e | 0xa0..=0xff) => Some(code),
        code @ 0x100..=0x0010_ffff => Some(code | 0x0100_0000),
        _ => None,
    }
}

/// Each keysym a layout can name `key` by, the one [`keysym`] gives first.
pub(crate) fn keysyms(key: Key) -> impl Iterator<Item = u32> {
    let older = match key {
        Key::Char(char) => char_keysyms(char).nth(1),
        Key::Named(_) | Key::Modifier(_) => None,
    };
    iter::once(keysym(key)).chain(older)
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
    fn a_character_with_an_older_keysym_has_both() {
        assert_eq!(char_keysyms('ф').collect::<Vec<_>>(), [0x0100_0444, 0x6c6]);
        assert_eq!(char_keysyms('€').collect::<Vec<_>>(), [0x0100_20ac, 0x20ac]);
        assert_eq!(char_keysyms('a').collect::<Vec<_>>(), [0x61]);
        assert_eq!(
            keysyms(Key::Char('ą')).collect::<Vec<_>>(),
            [0x0100_0105, 0x1b1]
        );
    }

    #[test]
    fn the_older_keysyms_are_sorted_for_the_search() {
        assert!(legacy::LEGACY.is_sorted_by_key(|&(char, _)| char));
    }

    #[test]
    fn the_names_are_sorted_for_the_search() {
        assert!(names::NAMES.is_sorted_by_key(|&(name, _)| name));
    }

    #[test]
    fn a_keymap_names_a_keysym_by_its_name_or_its_code_point() {
        let named = ["exclam", "Cyrillic_ef", "ISO_Level3_Shift", "1", "EuroSign"];
        assert_eq!(
            named.map(keysym_from_name),
            [
                Some(0x21),
                Some(0x6c6),
                Some(0xfe03),
                Some(0x31),
                Some(0x20ac)
            ]
        );
        let coded = [
            "U0444", "U00E9", "U20AC", "U1F389", "U0007", "U+0444", "NoSymbol",
        ];
        assert_eq!(
            coded.map(keysym_from_name),
            [
                Some(0x0100_0444),
                Some(0xe9),
                Some(0x0100_20ac),
                Some(0x0101_f389),
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn a_keysym_types_its_character_by_any_of_its_names() {
        let keysyms = [0x61, 0xe9, 0x6c6, 0x0100_0444, 0x20ac, 0xff0d, 0xfe03];
        assert_eq!(
            keysyms.map(keysym_char),
            [
                Some('a'),
                Some('é'),
                Some('ф'),
                Some('ф'),
                Some('€'),
                None,
                None
            ]
        );
    }

    #[test]
    fn function_keys_count_from_f1() {
        let f1 = Key::Named(Named::Function(FunctionKey::new(1).unwrap()));
        let f24 = Key::Named(Named::Function(FunctionKey::new(24).unwrap()));
        assert_eq!(keysym(f1), 0xffbe);
        assert_eq!(keysym(f24), 0xffd5);
    }
}
