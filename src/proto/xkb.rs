//! XKB keymaps in the text form compositors read: [`Keymap`] writes one for `letme`'s own
//! keys, [`CompiledKeymap`] reads the one a compositor compiled.

mod compiled;
mod parse;

pub(crate) use compiled::{CompiledKeymap, Stroke, modifier_keysyms};

use crate::proto::keysym::{
    ALT, BACKSPACE, CONTROL, DELETE, DOWN, END, ENTER, ESCAPE, F1, HOME, INSERT, LEFT, PAGE_DOWN,
    PAGE_UP, RIGHT, SHIFT, SUPER, TAB, UP,
};

/// An XKB keycode is the evdev code plus 8.
const KEYCODE_OFFSET: u32 = 8;
/// X11 apps under `XWayland` see XKB keycodes up to 255 only.
const LAST_KEY: u32 = 255 - KEYCODE_OFFSET;
/// The first key past a US keyboard's main block.
const SPARE_FIRST: u32 = 89;

/// A key for each keysym. A keysym a US keyboard has goes on that key, and a shifted one on its
/// second level, so an app that reads the key's code rather than its keysym (VS Code's shortcuts,
/// a browser's `KeyboardEvent.code`) sees the usual key and Shift. Any other keysym gets a spare
/// key of its own at the first level, so no Shift and no layout group is involved.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Keymap {
    /// Evdev code and keysym at the first level.
    keys: Vec<(u32, u32)>,
    /// Evdev code and keysym at the second level, which Shift selects. Each of these keys has a
    /// first level too.
    shifted: Vec<(u32, u32)>,
}

impl Keymap {
    /// The characters, named keys and modifiers of a US keyboard. Typing ASCII and pressing a
    /// shortcut then need no new keymap, which X11 apps under `XWayland` read only after a delay.
    pub(crate) fn us() -> Self {
        Self::default().with_us()
    }

    /// The keymap with the keys of a US keyboard added, where they are free.
    pub(crate) fn with_us(self) -> Self {
        let characters = ROWS
            .iter()
            .flat_map(|&(plain, shifted, _)| plain.chars().chain(shifted.chars()))
            .map(u32::from);
        let named = NAMED_KEYS.map(|(keysym, _)| keysym);
        let function = (0..)
            .zip(FUNCTION_KEYS)
            .map(|(after_f1, _)| F1.saturating_add(after_f1));
        characters
            .chain(named)
            .chain(function)
            .fold(self, |keymap, keysym| keymap.with(keysym).unwrap_or(keymap))
    }

    /// The keymap with `keysym` added, or `None` when no key is left for it. A shifted keysym
    /// brings Shift along. Keys already given out keep their keysyms, so a key held across the
    /// change stays the same.
    pub(crate) fn with(&self, keysym: u32) -> Option<Self> {
        if self.key(keysym).is_some() {
            return Some(self.clone());
        }
        self.with_shifted(keysym)
            .or_else(|| self.with_plain(keysym))
    }

    /// The keymap with only the keys of `keysyms`, each on the key it had. A key keeps both its
    /// levels.
    pub(crate) fn retain(&self, keysyms: &[u32]) -> Self {
        let kept: Vec<u32> = self
            .keys
            .iter()
            .chain(&self.shifted)
            .filter(|(_, keysym)| keysyms.contains(keysym))
            .map(|&(code, _)| code)
            .collect();
        let on_kept = |keys: &[(u32, u32)]| {
            keys.iter()
                .copied()
                .filter(|(code, _)| kept.contains(code))
                .collect()
        };
        Self {
            keys: on_kept(&self.keys),
            shifted: on_kept(&self.shifted),
        }
    }

    /// The evdev code of every key.
    pub(crate) fn codes(&self) -> impl Iterator<Item = u32> + '_ {
        self.keys.iter().map(|&(code, _)| code)
    }

    /// The evdev code of the key that produces `keysym`, and whether it takes Shift.
    pub(crate) fn key(&self, keysym: u32) -> Option<(u32, bool)> {
        let find = |keys: &[(u32, u32)]| {
            keys.iter()
                .find(|&&(_, known)| known == keysym)
                .map(|&(code, _)| code)
        };
        find(&self.keys)
            .map(|code| (code, false))
            .or_else(|| find(&self.shifted).map(|code| (code, true)))
    }

    /// Ends with the NUL compositors expect.
    pub(crate) fn text(&self) -> String {
        let mut keys = self.keys.clone();
        keys.sort_unstable();
        let last = keys.last().map_or(1, |&(code, _)| code);
        let keycode = |code: u32| code.saturating_add(KEYCODE_OFFSET);
        let mut lines = vec![
            "xkb_keymap {".to_owned(),
            "xkb_keycodes \"letme\" {".to_owned(),
            format!("minimum = {KEYCODE_OFFSET};"),
            format!("maximum = {};", keycode(last)),
        ];
        lines.extend(
            keys.iter()
                .map(|&(code, _)| format!("<K{code}> = {};", keycode(code))),
        );
        lines.extend([
            "};".to_owned(),
            "xkb_types \"letme\" { include \"complete\" };".to_owned(),
            "xkb_compatibility \"letme\" { include \"complete\" };".to_owned(),
            "xkb_symbols \"letme\" {".to_owned(),
        ]);
        lines.extend(keys.iter().map(|&(code, keysym)| {
            match self.shifted.iter().find(|&&(shifted, _)| shifted == code) {
                Some((_, shifted)) => {
                    format!("key <K{code}> {{ [ {keysym:#010x}, {shifted:#010x} ] }};")
                }
                None => format!("key <K{code}> {{ [ {keysym:#010x} ] }};"),
            }
        }));
        lines.extend(keys.iter().filter_map(|&(code, keysym)| {
            let (_, name, _) = modifier(keysym)?;
            Some(format!("modifier_map {name} {{ <K{code}> }};"))
        }));
        lines.extend(["};".to_owned(), "};".to_owned(), "\0".to_owned()]);
        lines.join("\n")
    }

    /// A shifted character of a US keyboard goes on the second level of its US key, under the
    /// character it shifts.
    fn with_shifted(&self, keysym: u32) -> Option<Self> {
        let (code, plain) = us_shifted(keysym)?;
        let mut keymap = self.with_plain(plain)?.with_plain(SHIFT)?;
        let level_free = keymap.shifted.iter().all(|&(used, _)| used != code);
        if keymap.key(plain) != Some((code, false)) || !level_free {
            return None;
        }
        keymap.shifted.push((code, keysym));
        Some(keymap)
    }

    fn with_plain(&self, keysym: u32) -> Option<Self> {
        if self.key(keysym).is_some() {
            return Some(self.clone());
        }
        let free = |code: &u32| self.keys.iter().all(|&(used, _)| used != *code);
        let spare = (SPARE_FIRST..=LAST_KEY).filter(|&code| !is_us_key(code));
        let code = us_key(keysym)
            .into_iter()
            .chain(spare)
            .chain(1..=LAST_KEY)
            .find(free)?;
        let mut keymap = self.clone();
        keymap.keys.push((code, keysym));
        Some(keymap)
    }
}

/// The bit Shift sets in the keymap's modifier mask.
pub(crate) const SHIFT_MASK: u32 = 1;

/// The bit a modifier keysym sets in the keymap's modifier mask.
pub(crate) fn modifier_mask(keysym: u32) -> Option<u32> {
    modifier(keysym).map(|(_, _, mask)| mask)
}

/// Each modifier keysym, the real modifier it sets, and that modifier's bit.
const MODIFIERS: [(u32, &str, u32); 4] = [
    (SHIFT, "Shift", SHIFT_MASK),
    (CONTROL, "Control", 4),
    (ALT, "Mod1", 8),
    (SUPER, "Mod4", 64),
];

fn modifier(keysym: u32) -> Option<(u32, &'static str, u32)> {
    MODIFIERS
        .into_iter()
        .find(|&(modifier, _, _)| modifier == keysym)
}

/// The rows of a US keyboard: the first level, the second, and the evdev code of the first key.
const ROWS: [(&str, &str, u32); 6] = [
    ("1234567890-=", "!@#$%^&*()_+", 2),
    ("qwertyuiop[]", "QWERTYUIOP{}", 16),
    ("asdfghjkl;'`", "ASDFGHJKL:\"~", 30),
    ("\\", "|", 43),
    ("zxcvbnm,./", "ZXCVBNM<>?", 44),
    (" ", "", 57),
];

/// The other keys of a US keyboard, by keysym, with their evdev codes.
const NAMED_KEYS: [(u32, u32); 18] = [
    (ESCAPE, 1),
    (BACKSPACE, 14),
    (TAB, 15),
    (ENTER, 28),
    (CONTROL, 29),
    (SHIFT, 42),
    (ALT, 56),
    (HOME, 102),
    (UP, 103),
    (PAGE_UP, 104),
    (LEFT, 105),
    (RIGHT, 106),
    (END, 107),
    (DOWN, 108),
    (PAGE_DOWN, 109),
    (INSERT, 110),
    (DELETE, 111),
    (SUPER, 125),
];

/// The evdev codes of F1 to F24.
const FUNCTION_KEYS: [u32; 24] = [
    59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 183, 184, 185, 186, 187, 188, 189, 190, 191,
    192, 193, 194,
];

/// The evdev code of the key a US keyboard has `keysym` on, at the first level.
fn us_key(keysym: u32) -> Option<u32> {
    if let Some(&(_, code)) = NAMED_KEYS.iter().find(|&&(named, _)| named == keysym) {
        return Some(code);
    }
    if let Some(after_f1) = keysym.checked_sub(F1) {
        let index = usize::try_from(after_f1).ok()?;
        if let Some(&code) = FUNCTION_KEYS.get(index) {
            return Some(code);
        }
    }
    let char = char::from_u32(keysym)?;
    ROWS.iter().find_map(|&(plain, _, first)| {
        let column = plain.find(char)?;
        first.checked_add(u32::try_from(column).ok()?)
    })
}

/// The evdev code of the key a US keyboard has `keysym` on at the second level, and the keysym at
/// its first.
fn us_shifted(keysym: u32) -> Option<(u32, u32)> {
    let char = char::from_u32(keysym)?;
    ROWS.iter().find_map(|&(plain, shifted, first)| {
        let column = shifted.find(char)?;
        let under = plain.chars().nth(column)?;
        Some((
            first.checked_add(u32::try_from(column).ok()?)?,
            u32::from(under),
        ))
    })
}

fn is_us_key(code: u32) -> bool {
    let in_row = |&(plain, _, first): &(&str, &str, u32)| {
        let length = u32::try_from(plain.len()).unwrap_or(0);
        code.checked_sub(first)
            .is_some_and(|column| column < length)
    };
    NAMED_KEYS.iter().any(|&(_, named)| named == code)
        || FUNCTION_KEYS.contains(&code)
        || ROWS.iter().any(in_row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keymap(keysyms: &[u32]) -> Keymap {
        keysyms
            .iter()
            .try_fold(Keymap::default(), |keymap, &keysym| keymap.with(keysym))
            .unwrap()
    }

    #[test]
    fn the_us_keymap_has_every_ascii_character_and_keys_to_spare() {
        let us = Keymap::us();
        assert_eq!(us.key(0x76), Some((47, false)));
        assert_eq!(us.key(0x56), Some((47, true)));
        assert_eq!(us.key(CONTROL), Some((29, false)));
        assert!((0x20..=0x7e).all(|keysym| us.key(keysym).is_some()));
        assert!(us.keys.len() < 150);
    }

    #[test]
    fn a_keysym_on_a_us_keyboard_gets_that_key() {
        let keysyms = [0x61, 0x76, 0x20, CONTROL, SUPER, ENTER, F1 + 23];
        let keymap = keymap(&keysyms);
        let codes = keysyms.map(|keysym| keymap.key(keysym).unwrap());
        let unshifted = [30, 47, 57, 29, 125, 28, 194].map(|code| (code, false));
        assert_eq!(codes, unshifted);
    }

    #[test]
    fn a_shifted_keysym_goes_under_the_one_it_shifts_and_brings_shift() {
        let keymap = keymap(&[0x21, 0x7e, 0x7c]);
        assert_eq!(keymap.key(0x21), Some((2, true)));
        assert_eq!(keymap.key(0x31), Some((2, false)));
        assert_eq!(keymap.key(0x7e), Some((41, true)));
        assert_eq!(keymap.key(0x7c), Some((43, true)));
        assert_eq!(keymap.key(SHIFT), Some((42, false)));
        assert!(
            keymap
                .text()
                .contains("key <K2> { [ 0x00000031, 0x00000021 ] };")
        );
    }

    #[test]
    fn a_keysym_without_its_key_goes_past_the_main_block_once() {
        let keymap = keymap(&[0x61, 0xe9, 0x0101_f389, 0xe9]);
        assert_eq!(keymap.key(0xe9), Some((89, false)));
        assert_eq!(keymap.key(0x0101_f389), Some((90, false)));
        assert_eq!(keymap.key(0x62), None);
    }

    #[test]
    fn spare_keys_skip_the_us_keys() {
        let spares: Vec<u32> = (0x0100_0100..0x0100_0100 + 20).collect();
        let keymap = keymap(&spares);
        assert_eq!(keymap.key(0x0100_0100 + 12), Some((101, false)));
        assert_eq!(keymap.key(0x0100_0100 + 13), Some((112, false)));
    }

    #[test]
    fn no_key_is_left_past_the_last_keycode() {
        let full = keymap(&(0x0100_0100..0x0100_0100 + 247).collect::<Vec<_>>());
        assert_eq!(full.with(0x0100_0000), None);
        assert!(full.with(0x0100_0100).is_some());
    }

    #[test]
    fn modifiers_set_their_bits_in_the_mask() {
        let masks = [SHIFT, CONTROL, ALT, SUPER, 0x61].map(modifier_mask);
        assert_eq!(masks, [Some(1), Some(4), Some(8), Some(64), None]);
    }

    #[test]
    fn the_us_keys_join_where_they_are_free() {
        let keymap = keymap(&[0xe9]).with_us();
        assert_eq!(keymap.key(0xe9), Some((89, false)));
        assert_eq!(keymap.key(0x61), Some((30, false)));
        assert_eq!(keymap.key(0x41), Some((30, true)));
    }

    #[test]
    fn retained_keys_stay_on_their_keys() {
        let keymap = keymap(&[0x61, 0xe9, CONTROL]).retain(&[0xe9, CONTROL]);
        assert_eq!(keymap.key(0xe9), Some((89, false)));
        assert_eq!(keymap.key(CONTROL), Some((29, false)));
        assert_eq!(keymap.key(0x61), None);
    }

    #[test]
    fn a_retained_key_keeps_both_levels() {
        let keymap = keymap(&[0x21, 0x61]).retain(&[0x21]);
        assert_eq!(keymap.key(0x21), Some((2, true)));
        assert_eq!(keymap.key(0x31), Some((2, false)));
        assert_eq!(keymap.key(0x61), None);
    }

    #[test]
    fn the_text_lists_keys_in_order_and_ends_with_nul() {
        let expected = "xkb_keymap {
xkb_keycodes \"letme\" {
minimum = 8;
maximum = 38;
<K29> = 37;
<K30> = 38;
};
xkb_types \"letme\" { include \"complete\" };
xkb_compatibility \"letme\" { include \"complete\" };
xkb_symbols \"letme\" {
key <K29> { [ 0x0000ffe3 ] };
key <K30> { [ 0x00000061 ] };
modifier_map Control { <K29> };
};
};
\0";
        assert_eq!(keymap(&[0x61, CONTROL]).text(), expected);
    }
}
