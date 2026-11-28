//! A keymap a compositor compiled, read back: which key types each keysym, at which level, and
//! which modifier keys select that level. Only Shift, `ISO_Level3_Shift` (`AltGr` on most
//! layouts) and `ISO_Level5_Shift` select levels: the other modifiers change what apps do with
//! a key, not the character it types.

use super::parse::{self, Parsed, Term};
use super::{KEYCODE_OFFSET, LAST_KEY};
use crate::proto::keysym::{CONTROL, SHIFT, SUPER, keysym_char};

/// The last code a Linux input device sends, `KEY_MAX`.
const KEY_MAX: u32 = 0x2ff;

/// XKB has at most four groups.
const MAX_GROUPS: usize = 4;

const ISO_LEVEL3_SHIFT: u32 = 0xfe03;
const ISO_LEVEL5_SHIFT: u32 = 0xfe11;
const SHIFT_R: u32 = 0xffe2;

/// The keys that select levels, in the order a stroke presses them. Shift goes last, so a level
/// key with a shifted level of its own is pressed before Shift changes it.
const LEVEL_KEYS: [&[u32]; 3] = [&[ISO_LEVEL3_SHIFT], &[ISO_LEVEL5_SHIFT], &[SHIFT, SHIFT_R]];

/// The real modifiers and their bits.
const REAL_MODIFIERS: [(&str, u32); 8] = [
    ("Shift", 1),
    ("Lock", 1 << 1),
    ("Control", 1 << 2),
    ("Mod1", 1 << 3),
    ("Mod2", 1 << 4),
    ("Mod3", 1 << 5),
    ("Mod4", 1 << 6),
    ("Mod5", 1 << 7),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CompiledKeymap {
    /// Sorted by code.
    keys: Vec<Key>,
    types: Vec<KeyType>,
}

/// A key to press: its evdev code, and the modifier keys to hold while it is down, in the order
/// to press them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stroke {
    pub(crate) code: u32,
    pub(crate) modifiers: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    code: u32,
    /// The modifiers the key sets while it is down.
    sets: u32,
    groups: Vec<Group>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Group {
    /// An index into the types.
    kind: usize,
    levels: Vec<Option<u32>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KeyType {
    mask: u32,
    /// The modifiers that select a level, and the level, counted from 0.
    map: Vec<(u32, usize)>,
}

impl CompiledKeymap {
    /// `None` when the text holds no keys.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        parse::parse(text).map(|parsed| resolve(&parsed))
    }

    /// The key that types one of `keysyms` in layout `group` while `locked` modifiers are locked:
    /// a key X11 apps see first, then the fewest modifier keys, the lowest level, the lowest code.
    pub(crate) fn stroke(&self, keysyms: &[u32], group: u32, locked: u32) -> Option<Stroke> {
        let search = Search {
            keymap: self,
            keysyms,
            group,
            locked,
            level_keys: self.level_keys(group),
        };
        self.keys
            .iter()
            .filter_map(|key| search.key_stroke(key))
            .min_by_key(|(modifiers, level, stroke)| (stroke.code > LAST_KEY, *modifiers, *level))
            .map(|(_, _, stroke)| stroke)
    }

    /// [`CompiledKeymap::stroke`] in the other groups, the first group first. Apps match a
    /// shortcut's letter in every group, so on a Russian layout Ctrl and the key that types `v`
    /// in the US group pastes.
    pub(crate) fn stroke_in_other_groups(
        &self,
        keysyms: &[u32],
        group: u32,
        locked: u32,
    ) -> Option<Stroke> {
        let groups = self.keys.iter().map(|key| key.groups.len()).max()?;
        (0..u32::try_from(groups).ok()?)
            .filter(|&other| other != group)
            .find_map(|other| self.stroke(keysyms, other, locked))
    }

    /// The evdev code of every key.
    pub(crate) fn codes(&self) -> impl Iterator<Item = u32> + '_ {
        self.keys.iter().map(|key| key.code)
    }

    /// The first key whose first level in `group` is one of `keysyms`.
    pub(crate) fn modifier_key(&self, keysyms: &[u32], group: u32) -> Option<u32> {
        self.keys
            .iter()
            .find(|key| {
                let first = key.group(group).and_then(|group| group.levels.first());
                first
                    .copied()
                    .flatten()
                    .is_some_and(|keysym| keysyms.contains(&keysym))
            })
            .map(|key| key.code)
    }

    /// The code and the modifiers of each key that selects levels in `group`.
    fn level_keys(&self, group: u32) -> Vec<(u32, u32)> {
        LEVEL_KEYS
            .iter()
            .filter_map(|keysyms| {
                let code = self.modifier_key(keysyms, group)?;
                let key = self.keys.iter().find(|key| key.code == code)?;
                (key.sets != 0).then_some((code, key.sets))
            })
            .collect()
    }
}

/// A search for the key that types one of `keysyms`.
struct Search<'a> {
    keymap: &'a CompiledKeymap,
    keysyms: &'a [u32],
    group: u32,
    locked: u32,
    level_keys: Vec<(u32, u32)>,
}

impl Search<'_> {
    /// The best level of `key` that types one of the keysyms: the number of modifier keys, the
    /// level, and the stroke.
    fn key_stroke(&self, key: &Key) -> Option<(usize, usize, Stroke)> {
        let group = key.group(self.group)?;
        let wanted =
            |keysym: &Option<u32>| keysym.is_some_and(|keysym| self.keysyms.contains(&keysym));
        group
            .levels
            .iter()
            .enumerate()
            .filter(|&(_, keysym)| wanted(keysym))
            .filter_map(|(level, _)| {
                let modifiers = self.reach(group, level)?;
                let count = modifiers.len();
                let stroke = Stroke {
                    code: key.code,
                    modifiers,
                };
                Some((count, level, stroke))
            })
            .min_by_key(|&(modifiers, level, _)| (modifiers, level))
    }

    /// The fewest level keys that select `level` of `group` while the locked modifiers are
    /// locked: Caps Lock makes Shift select a letter's lower case.
    fn reach(&self, group: &Group, level: usize) -> Option<Vec<u32>> {
        let count = u32::try_from(self.level_keys.len()).ok()?;
        let mut subsets: Vec<u32> = (0..1_u32.checked_shl(count)?).collect();
        subsets.sort_by_key(|subset| subset.count_ones());
        let kind = self.keymap.types.get(group.kind);
        subsets.into_iter().find_map(|subset| {
            let chosen: Vec<(u32, u32)> = (0..)
                .zip(&self.level_keys)
                .filter(|&(index, _)| subset.checked_shr(index).is_some_and(|bits| bits & 1 == 1))
                .map(|(_, &key)| key)
                .collect();
            let active = chosen
                .iter()
                .fold(self.locked, |mask, &(_, sets)| mask | sets);
            let selected = kind.map_or(0, |kind| kind.level(active));
            (selected == level).then(|| chosen.iter().map(|&(code, _)| code).collect())
        })
    }
}

/// The keysyms of the modifier keys for Shift, Control, Alt and Super.
pub(crate) fn modifier_keysyms(keysym: u32) -> &'static [u32] {
    const ALT: u32 = crate::proto::keysym::ALT;
    match keysym {
        SHIFT => &[SHIFT, SHIFT_R],
        CONTROL => &[CONTROL, 0xffe4],
        ALT => &[ALT, 0xffea],
        SUPER => &[SUPER, 0xffec],
        _ => &[],
    }
}

impl Key {
    /// The group the key uses while layout `group` is active: a key with fewer groups wraps
    /// around, as XKB does by default.
    fn group(&self, group: u32) -> Option<&Group> {
        let count = u32::try_from(self.groups.len()).ok()?;
        let index = group.checked_rem(count)?;
        self.groups.get(usize::try_from(index).ok()?)
    }
}

impl KeyType {
    fn level(&self, active: u32) -> usize {
        let relevant = active & self.mask;
        self.map
            .iter()
            .find(|&&(modifiers, _)| modifiers == relevant)
            .map_or(0, |&(_, level)| level)
    }
}

fn resolve(parsed: &Parsed) -> CompiledKeymap {
    let modifier_map = modifier_map(parsed);
    let virtual_masks = virtual_masks(parsed, &modifier_map);
    let masks = Masks {
        virtual_masks: &virtual_masks,
    };
    let types = parsed
        .types
        .iter()
        .map(|kind| key_type(kind, &masks))
        .collect();
    let mut keys: Vec<Key> = parsed
        .keys
        .iter()
        .filter_map(|key| resolve_key(parsed, key, &modifier_map, &masks))
        .collect();
    keys.sort_by_key(|key| key.code);
    CompiledKeymap { keys, types }
}

/// Each key name in the modifier map, and its real modifiers.
fn modifier_map(parsed: &Parsed) -> Vec<(String, u32)> {
    let mut map: Vec<(String, u32)> = Vec::new();
    for (modifier, keys) in &parsed.modifier_map {
        let Some(bit) = real_modifier(modifier) else {
            continue;
        };
        for name in keys {
            let name = canonical_name(parsed, name);
            match map.iter_mut().find(|(known, _)| known == name) {
                Some((_, mask)) => *mask |= bit,
                None => map.push((name.to_owned(), bit)),
            }
        }
    }
    map
}

/// The real modifiers of each virtual modifier: the mapping the keymap gives, or else the real
/// modifiers of the keys whose keysym an `interpret` gives the virtual modifier to.
fn virtual_masks(parsed: &Parsed, modifier_map: &[(String, u32)]) -> Vec<(String, u32)> {
    let mut masks: Vec<(String, u32)> = Vec::new();
    for (name, terms) in &parsed.virtual_modifiers {
        let mask = Masks::default().of(terms);
        masks.push((name.clone(), mask));
    }
    for (keysym, name) in &parsed.interprets {
        if masks.iter().any(|(known, _)| known == name) && !is_derived(parsed, name) {
            continue;
        }
        let mask = keys_with_first(parsed, *keysym)
            .map(|key| mask_of_key(modifier_map, canonical_name(parsed, &key.name)))
            .fold(0, |mask, key| mask | key);
        match masks.iter_mut().find(|(known, _)| known == name) {
            Some((_, known)) => *known |= mask,
            None => masks.push((name.clone(), mask)),
        }
    }
    masks
}

/// Whether the keymap gives no mapping of its own for the virtual modifier `name`.
fn is_derived(parsed: &Parsed, name: &str) -> bool {
    parsed
        .virtual_modifiers
        .iter()
        .all(|(declared, _)| declared != name)
}

/// The keys that have `keysym` at the first level of a group.
fn keys_with_first(parsed: &Parsed, keysym: u32) -> impl Iterator<Item = &parse::Key> {
    parsed.keys.iter().filter(move |key| {
        key.groups
            .iter()
            .any(|(_, levels)| levels.first() == Some(&Some(keysym)))
    })
}

fn mask_of_key(modifier_map: &[(String, u32)], name: &str) -> u32 {
    modifier_map
        .iter()
        .find(|(known, _)| known == name)
        .map_or(0, |&(_, mask)| mask)
}

/// Reads modifier names as masks.
#[derive(Default)]
struct Masks<'a> {
    virtual_masks: &'a [(String, u32)],
}

impl Masks<'_> {
    fn of(&self, terms: &[Term]) -> u32 {
        terms
            .iter()
            .map(|term| self.term(term))
            .fold(0, |mask, term| mask | term)
    }

    fn term(&self, term: &Term) -> u32 {
        match term {
            Term::Mask(mask) => *mask,
            Term::Name(name) if name.eq_ignore_ascii_case("none") => 0,
            Term::Name(name) if name.eq_ignore_ascii_case("all") => u32::MAX,
            Term::Name(name) => real_modifier(name).unwrap_or_else(|| {
                self.virtual_masks
                    .iter()
                    .find(|(known, _)| known == name)
                    .map_or(0, |&(_, mask)| mask)
            }),
        }
    }
}

fn real_modifier(name: &str) -> Option<u32> {
    REAL_MODIFIERS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|&(_, bit)| bit)
}

/// An entry whose modifiers map to no real modifier is never selected, as in libxkbcommon.
fn key_type(kind: &parse::Type, masks: &Masks<'_>) -> KeyType {
    let mask = masks.of(&kind.modifiers);
    let map = kind
        .map
        .iter()
        .filter_map(|(terms, level)| {
            let modifiers = masks.of(terms) & mask;
            (terms.is_empty() || modifiers != 0).then_some((modifiers, *level))
        })
        .collect();
    KeyType { mask, map }
}

fn resolve_key(
    parsed: &Parsed,
    key: &parse::Key,
    modifier_map: &[(String, u32)],
    masks: &Masks<'_>,
) -> Option<Key> {
    let name = canonical_name(parsed, &key.name);
    let (_, keycode) = parsed.keycodes.iter().find(|(known, _)| known == name)?;
    let code = keycode
        .checked_sub(KEYCODE_OFFSET)
        .filter(|&code| code <= KEY_MAX)?;
    let last = key
        .groups
        .iter()
        .map(|&(index, _)| index)
        .filter(|&index| index < MAX_GROUPS)
        .max()?;
    let mut groups = vec![Group::default(); last.checked_add(1)?];
    for (index, levels) in &key.groups {
        if let Some(group) = groups.get_mut(*index) {
            group.kind = type_index(parsed, key, *index, levels);
            group.levels.clone_from(levels);
        }
    }
    let first_levels = groups
        .iter()
        .filter_map(|group| group.levels.first().copied().flatten());
    let sets = first_levels
        .flat_map(|keysym| {
            let interprets = parsed.interprets.iter();
            interprets.filter(move |&&(interpreted, _)| interpreted == keysym)
        })
        .map(|(_, modifier)| masks.term(&Term::Name(modifier.clone())))
        .fold(mask_of_key(modifier_map, name), |mask, sets| mask | sets);
    Some(Key { code, sets, groups })
}

/// The name an alias stands for, or `name` itself.
fn canonical_name<'a>(parsed: &'a Parsed, name: &'a str) -> &'a str {
    parsed
        .aliases
        .iter()
        .find(|(alias, _)| alias == name)
        .map_or(name, |(_, real)| real.as_str())
}

/// The type of group `index` of `key`: the one the keymap names for the group, for every group,
/// or else the one libxkbcommon picks from the keysyms. A name the keymap does not define is
/// the first type, as in libxkbcommon.
fn type_index(parsed: &Parsed, key: &parse::Key, index: usize, levels: &[Option<u32>]) -> usize {
    let named = key
        .types
        .iter()
        .find(|(group, _)| *group == Some(index))
        .or_else(|| key.types.iter().find(|(group, _)| group.is_none()))
        .map(|(_, name)| name.as_str());
    let Some(name) = named.or_else(|| automatic_type(levels)) else {
        return 0;
    };
    parsed
        .types
        .iter()
        .position(|kind| kind.name == name)
        .unwrap_or(0)
}

/// libxkbcommon's `FindAutomaticType`: a type by the number of levels and the case of the
/// keysyms on them.
fn automatic_type(levels: &[Option<u32>]) -> Option<&'static str> {
    let keysym = |level: usize| levels.get(level).copied().flatten();
    let cased = |lower: usize| is_lower(keysym(lower)) && is_upper(keysym(lower.saturating_add(1)));
    let keypad = is_keypad(keysym(0)) || is_keypad(keysym(1));
    match levels.len() {
        0 | 1 => Some("ONE_LEVEL"),
        2 if cased(0) => Some("ALPHABETIC"),
        2 if keypad => Some("KEYPAD"),
        2 => Some("TWO_LEVEL"),
        3 | 4 if cased(0) && cased(2) => Some("FOUR_LEVEL_ALPHABETIC"),
        3 | 4 if cased(0) => Some("FOUR_LEVEL_SEMIALPHABETIC"),
        3 | 4 if keypad => Some("FOUR_LEVEL_KEYPAD"),
        3 | 4 => Some("FOUR_LEVEL"),
        _ => None,
    }
}

/// A lower-case letter: one with an upper case of its own.
fn is_lower(keysym: Option<u32>) -> bool {
    keysym
        .and_then(keysym_char)
        .is_some_and(|char| !char.to_uppercase().eq([char]) && char.to_lowercase().eq([char]))
}

/// An upper-case letter: one with a lower case of its own.
fn is_upper(keysym: Option<u32>) -> bool {
    keysym
        .and_then(keysym_char)
        .is_some_and(|char| !char.to_lowercase().eq([char]))
}

/// `KP_Space` to `KP_Equal`.
fn is_keypad(keysym: Option<u32>) -> bool {
    keysym.is_some_and(|keysym| (0xff80..=0xffbd).contains(&keysym))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::keysym::{char_keysyms, keysym_from_name};

    // Dumped with libxkbcommon 1.13.2: `xkbcli compile-keymap --layout <layout>`, and as
    // libei 1.6.0's eis-demo-server sends it, from `xkb_keymap_get_as_string`, which compositors
    // call too: keysyms as numbers, and no unused types or interprets.
    const US: &str = include_str!("fixtures/us.xkb");
    const DE: &str = include_str!("fixtures/de.xkb");
    const FR: &str = include_str!("fixtures/fr.xkb");
    const RU: &str = include_str!("fixtures/ru.xkb");
    const US_RU: &str = include_str!("fixtures/us-ru.xkb");
    const EIS_DE: &str = include_str!("fixtures/eis-de.xkb");
    const EIS_US_RU: &str = include_str!("fixtures/eis-us-ru.xkb");

    /// The bit Caps Lock sets in a locked modifier mask.
    const LOCK_MASK: u32 = 1 << 1;

    /// The evdev codes of the modifier keys in the fixtures.
    const SHIFT_KEY: u32 = 42;
    const LEVEL3_KEY: u32 = 84;

    fn stroke(keymap: &CompiledKeymap, char: char, group: u32) -> Option<(u32, Vec<u32>)> {
        let keysyms: Vec<u32> = char_keysyms(char).collect();
        let stroke = keymap.stroke(&keysyms, group, 0)?;
        Some((stroke.code, stroke.modifiers))
    }

    fn keymap(text: &str) -> CompiledKeymap {
        CompiledKeymap::parse(text).unwrap()
    }

    #[test]
    fn on_a_us_layout_shift_selects_the_second_level() {
        let us = keymap(US);
        assert_eq!(stroke(&us, 'a', 0), Some((30, vec![])));
        assert_eq!(stroke(&us, 'A', 0), Some((30, vec![SHIFT_KEY])));
        assert_eq!(stroke(&us, '!', 0), Some((2, vec![SHIFT_KEY])));
        assert_eq!(stroke(&us, ' ', 0), Some((57, vec![])));
        assert_eq!(stroke(&us, 'é', 0), None);
    }

    #[test]
    fn a_character_on_two_keys_takes_the_one_without_modifiers() {
        let us = keymap(US);
        assert_eq!(stroke(&us, '<', 0), Some((86, vec![])));
    }

    #[test]
    fn on_a_german_layout_altgr_selects_the_third_level() {
        let de = keymap(DE);
        assert_eq!(stroke(&de, 'z', 0), Some((21, vec![])));
        assert_eq!(stroke(&de, 'y', 0), Some((44, vec![])));
        assert_eq!(stroke(&de, 'Ü', 0), Some((26, vec![SHIFT_KEY])));
        assert_eq!(stroke(&de, '@', 0), Some((16, vec![LEVEL3_KEY])));
        assert_eq!(stroke(&de, '€', 0), Some((18, vec![LEVEL3_KEY])));
        assert_eq!(stroke(&de, 'Ω', 0), Some((16, vec![LEVEL3_KEY, SHIFT_KEY])));
        assert_eq!(stroke(&de, 'ß', 0), Some((12, vec![])));
    }

    #[test]
    fn a_level_that_needs_caps_lock_is_out_of_reach() {
        let de = keymap(DE);
        assert_eq!(stroke(&de, 'ẞ', 0), Some((31, vec![LEVEL3_KEY, SHIFT_KEY])));
        let ssharp_key = |stroke: &Stroke| stroke.code == 12;
        let keysyms: Vec<u32> = char_keysyms('ẞ').collect();
        let with_lock = de.stroke(&keysyms, 0, LOCK_MASK).unwrap();
        assert!(ssharp_key(&with_lock), "{with_lock:?}");
    }

    #[test]
    fn on_a_french_layout_digits_take_shift() {
        let fr = keymap(FR);
        assert_eq!(stroke(&fr, 'a', 0), Some((16, vec![])));
        assert_eq!(stroke(&fr, '1', 0), Some((2, vec![SHIFT_KEY])));
        assert_eq!(stroke(&fr, 'é', 0), Some((3, vec![])));
        assert_eq!(stroke(&fr, '@', 0), Some((11, vec![LEVEL3_KEY])));
    }

    #[test]
    fn a_russian_layout_names_its_letters_by_their_older_keysyms() {
        let ru = keymap(RU);
        assert_eq!(stroke(&ru, 'ф', 0), Some((30, vec![])));
        assert_eq!(stroke(&ru, 'Ф', 0), Some((30, vec![SHIFT_KEY])));
        assert_eq!(stroke(&ru, '№', 0), Some((4, vec![SHIFT_KEY])));
        assert_eq!(stroke(&ru, 'v', 0), None);
    }

    #[test]
    fn the_active_group_decides_what_a_key_types() {
        let us_ru = keymap(US_RU);
        assert_eq!(stroke(&us_ru, 'v', 0), Some((47, vec![])));
        assert_eq!(stroke(&us_ru, 'v', 1), None);
        assert_eq!(stroke(&us_ru, 'м', 1), Some((47, vec![])));
        assert_eq!(stroke(&us_ru, 'м', 0), None);
        assert_eq!(stroke(&us_ru, ' ', 1), Some((57, vec![])));
    }

    #[test]
    fn a_shortcut_letter_is_found_in_another_group() {
        let us_ru = keymap(US_RU);
        let v = [u32::from('v')];
        let stroke = us_ru.stroke_in_other_groups(&v, 1, 0).unwrap();
        assert_eq!((stroke.code, stroke.modifiers), (47, vec![]));
        assert_eq!(us_ru.stroke_in_other_groups(&v, 0, 0), None);
    }

    #[test]
    fn caps_lock_makes_shift_select_the_lower_case() {
        let us = keymap(US);
        let stroke = |char: char| {
            let keysyms: Vec<u32> = char_keysyms(char).collect();
            let stroke = us.stroke(&keysyms, 0, LOCK_MASK).unwrap();
            (stroke.code, stroke.modifiers)
        };
        assert_eq!(stroke('a'), (30, vec![SHIFT_KEY]));
        assert_eq!(stroke('A'), (30, vec![]));
        assert_eq!(stroke('1'), (2, vec![]));
    }

    #[test]
    fn the_keymap_a_server_sends_types_as_the_full_one_does() {
        let chars: Vec<char> = (' '..='~')
            .chain("äöüßÄÖÜẞ€µ²³§°´".chars())
            .chain("абвгдеёжзийклмнопрстуфхцчшщъыьэюяЁЖЭ№".chars())
            .collect();
        let at = Some((16, vec![LEVEL3_KEY]));
        assert_eq!(stroke(&keymap(EIS_DE), '@', 0), at);
        for (sent, full, groups) in [(EIS_DE, DE, 1), (EIS_US_RU, US_RU, 2)] {
            let (sent, full) = (keymap(sent), keymap(full));
            for group in 0..groups {
                let strokes = |keymap| chars.iter().map(move |&char| stroke(keymap, char, group));
                assert!(strokes(&sent).eq(strokes(&full)));
            }
        }
    }

    #[test]
    fn modifier_keys_are_found_by_their_keysyms() {
        let de = keymap(DE);
        let control = modifier_keysyms(CONTROL);
        assert_eq!(de.modifier_key(control, 0), Some(29));
        assert_eq!(de.modifier_key(modifier_keysyms(SHIFT), 0), Some(SHIFT_KEY));
        let alt = modifier_keysyms(crate::proto::keysym::ALT);
        assert_eq!(de.modifier_key(alt, 0), Some(56));
        assert_eq!(de.modifier_key(modifier_keysyms(SUPER), 0), Some(125));
    }

    #[test]
    fn a_named_key_is_found_at_its_first_level() {
        let us_ru = keymap(US_RU);
        let enter = keysym_from_name("Return").unwrap();
        let stroke = us_ru.stroke(&[enter], 1, 0).unwrap();
        assert_eq!((stroke.code, stroke.modifiers), (28, vec![]));
    }

    #[test]
    fn altgr_sets_the_modifier_its_interpret_maps() {
        let de = keymap(DE);
        let altgr = de.keys.iter().find(|key| key.code == 100).unwrap();
        assert_eq!(altgr.sets, 1 << 7);
        let shift = de.keys.iter().find(|key| key.code == SHIFT_KEY).unwrap();
        assert_eq!(shift.sets, 1);
    }

    #[test]
    fn a_key_without_a_type_gets_the_one_its_keysyms_ask_for() {
        let letter = [Some(0x61), Some(0x41)];
        let digit = [Some(0x31), Some(0x21)];
        let keypad = [Some(0xff9c), Some(0xffb1)];
        let mixed = [Some(0x71), Some(0x51), Some(0x40), Some(0x07d9)];
        let both = [Some(0x61), Some(0x41), Some(0xe6), Some(0xc6)];
        assert_eq!(automatic_type(&letter), Some("ALPHABETIC"));
        assert_eq!(automatic_type(&digit), Some("TWO_LEVEL"));
        assert_eq!(automatic_type(&keypad), Some("KEYPAD"));
        assert_eq!(automatic_type(&mixed), Some("FOUR_LEVEL_SEMIALPHABETIC"));
        assert_eq!(automatic_type(&both), Some("FOUR_LEVEL_ALPHABETIC"));
        assert_eq!(automatic_type(&[None; 5]), None);
    }
}
