use std::fmt;
use std::str::FromStr;

use crate::{Error, FunctionKey, Key, Modifier, Named, Result};

/// Parses from text such as `ctrl+shift+t`. Names and letters ignore case. `cmd`, `win` and
/// `meta` mean [`Modifier::Super`]. To press `+` as the key, write `ctrl++`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Combo {
    modifiers: Vec<Modifier>,
    key: Key,
}

impl Combo {
    /// A modifier listed twice counts once. A letter key ignores case.
    ///
    /// Returns [`Error::InvalidCombo`] when the key is one of the modifiers.
    pub fn new(modifiers: impl IntoIterator<Item = Modifier>, key: Key) -> Result<Self> {
        let mut unique = Vec::new();
        for modifier in modifiers {
            if !unique.contains(&modifier) {
                unique.push(modifier);
            }
        }
        let combo = Self {
            modifiers: unique,
            key: ignore_case_of(key),
        };
        if matches!(key, Key::Modifier(modifier) if combo.modifiers.contains(&modifier)) {
            return Err(Error::InvalidCombo(combo.to_string()));
        }
        Ok(combo)
    }

    pub(crate) fn shortcut(modifier: Modifier, char: char) -> Self {
        Self {
            modifiers: vec![modifier],
            key: ignore_case_of(Key::Char(char)),
        }
    }

    /// [`LetMe::press`](crate::LetMe::press) presses these in this order and releases them in
    /// reverse.
    #[must_use]
    pub fn modifiers(&self) -> &[Modifier] {
        &self.modifiers
    }

    #[must_use]
    pub fn key(&self) -> Key {
        self.key
    }
}

impl From<Key> for Combo {
    fn from(key: Key) -> Self {
        Self {
            modifiers: Vec::new(),
            key: ignore_case_of(key),
        }
    }
}

/// The types [`LetMe::press`](crate::LetMe::press) accepts.
pub trait IntoCombo: sealed::Sealed {
    fn into_combo(self) -> Result<Combo>;
}

mod sealed {
    pub trait Sealed {}
}

impl sealed::Sealed for Combo {}
impl IntoCombo for Combo {
    fn into_combo(self) -> Result<Combo> {
        Ok(self)
    }
}

impl sealed::Sealed for &Combo {}
impl IntoCombo for &Combo {
    fn into_combo(self) -> Result<Combo> {
        Ok(self.clone())
    }
}

impl sealed::Sealed for Key {}
impl IntoCombo for Key {
    fn into_combo(self) -> Result<Combo> {
        Ok(Combo::from(self))
    }
}

impl sealed::Sealed for &str {}
impl IntoCombo for &str {
    fn into_combo(self) -> Result<Combo> {
        self.parse()
    }
}

impl sealed::Sealed for String {}
impl IntoCombo for String {
    fn into_combo(self) -> Result<Combo> {
        self.parse()
    }
}

impl sealed::Sealed for &String {}
impl IntoCombo for &String {
    fn into_combo(self) -> Result<Combo> {
        self.parse()
    }
}

impl FromStr for Combo {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self> {
        let invalid = || Error::InvalidCombo(text.to_owned());
        let (modifier_names, key_name) = split_key(text.trim()).ok_or_else(invalid)?;
        let key = parse_key(key_name.trim()).ok_or_else(invalid)?;
        let modifiers: Vec<Modifier> = modifier_names
            .iter()
            .map(|name| parse_modifier(name.trim()))
            .collect::<Option<_>>()
            .ok_or_else(invalid)?;
        Self::new(modifiers, key)
    }
}

/// Writes the form [`FromStr`] reads back: `ctrl+shift+t`, `alt+f4`, `ctrl+space`.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for &modifier in &self.modifiers {
            write!(f, "{}+", modifier_name(modifier))?;
        }
        match self.key {
            Key::Char(' ') => f.write_str("space"),
            Key::Char(char) => write!(f, "{char}"),
            Key::Named(named) => f.write_str(&named_name(named)),
            Key::Modifier(modifier) => f.write_str(modifier_name(modifier)),
        }
    }
}

fn modifier_name(modifier: Modifier) -> &'static str {
    match modifier {
        Modifier::Shift => "shift",
        Modifier::Control => "ctrl",
        Modifier::Alt => "alt",
        Modifier::Super => "super",
    }
}

fn named_name(named: Named) -> String {
    let name = match named {
        Named::Enter => "enter",
        Named::Tab => "tab",
        Named::Escape => "escape",
        Named::Backspace => "backspace",
        Named::Delete => "delete",
        Named::Insert => "insert",
        Named::Home => "home",
        Named::End => "end",
        Named::PageUp => "pageup",
        Named::PageDown => "pagedown",
        Named::Left => "left",
        Named::Right => "right",
        Named::Up => "up",
        Named::Down => "down",
        Named::Function(function) => return format!("f{}", function.number()),
    };
    name.to_owned()
}

fn ignore_case_of(key: Key) -> Key {
    if let Key::Char(char) = key {
        Key::Char(ignore_case(char))
    } else {
        key
    }
}

fn split_key(text: &str) -> Option<(Vec<&str>, &str)> {
    if text == "+" {
        return Some((Vec::new(), "+"));
    }
    if let Some(modifier_names) = text.strip_suffix("++") {
        if modifier_names.is_empty() {
            return None;
        }
        return Some((modifier_names.split('+').collect(), "+"));
    }
    match text.rsplit_once('+') {
        Some((modifier_names, key_name)) => Some((modifier_names.split('+').collect(), key_name)),
        None => Some((Vec::new(), text)),
    }
}

fn parse_key(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(char), None) = (chars.next(), chars.next()) {
        return Some(Key::Char(ignore_case(char)));
    }
    let name = name.to_ascii_lowercase();
    if name == "space" {
        return Some(Key::Char(' '));
    }
    parse_modifier(&name)
        .map(Key::Modifier)
        .or_else(|| parse_named(&name).map(Key::Named))
}

fn ignore_case(char: char) -> char {
    let mut lower = char.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(only), None) => only,
        _ => char,
    }
}

fn parse_modifier(name: &str) -> Option<Modifier> {
    match name.to_ascii_lowercase().as_str() {
        "shift" => Some(Modifier::Shift),
        "ctrl" | "control" => Some(Modifier::Control),
        "alt" | "option" => Some(Modifier::Alt),
        "super" | "cmd" | "command" | "win" | "meta" => Some(Modifier::Super),
        _ => None,
    }
}

fn parse_named(name: &str) -> Option<Named> {
    let named = match name {
        "enter" | "return" => Named::Enter,
        "tab" => Named::Tab,
        "esc" | "escape" => Named::Escape,
        "backspace" => Named::Backspace,
        "del" | "delete" => Named::Delete,
        "ins" | "insert" => Named::Insert,
        "home" => Named::Home,
        "end" => Named::End,
        "pgup" | "pageup" => Named::PageUp,
        "pgdn" | "pagedown" => Named::PageDown,
        "left" => Named::Left,
        "right" => Named::Right,
        "up" => Named::Up,
        "down" => Named::Down,
        _ => return parse_function(name),
    };
    Some(named)
}

fn parse_function(name: &str) -> Option<Named> {
    let number = name.strip_prefix('f')?.parse().ok()?;
    FunctionKey::new(number).map(Named::Function)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> Combo {
        text.parse().unwrap()
    }

    #[test]
    fn modifiers_keep_their_order_once() {
        let parsed = combo("Ctrl+Shift+ctrl+t");
        assert_eq!(parsed.modifiers(), [Modifier::Control, Modifier::Shift]);
        assert_eq!(parsed.key(), Key::Char('t'));
    }

    #[test]
    fn letters_ignore_case() {
        assert_eq!(combo("ctrl+T"), combo("ctrl+t"));
        assert_eq!(combo("ctrl+É").key(), Key::Char('é'));
    }

    #[test]
    fn spaces_around_names_are_ignored() {
        assert_eq!(combo(" ctrl + shift + t "), combo("ctrl+shift+t"));
    }

    #[test]
    fn plus_and_space_are_characters() {
        assert_eq!(combo("ctrl++").key(), Key::Char('+'));
        assert_eq!(combo("+").key(), Key::Char('+'));
        assert_eq!(combo("ctrl+space").key(), Key::Char(' '));
    }

    #[test]
    fn named_and_function_keys() {
        assert_eq!(
            combo("alt+F4").key(),
            Key::Named(Named::Function(FunctionKey::new(4).unwrap()))
        );
        assert_eq!(combo("cmd+Enter").modifiers(), [Modifier::Super]);
        assert_eq!(combo("super").key(), Key::Modifier(Modifier::Super));
    }

    #[test]
    fn new_counts_a_repeated_modifier_once_and_ignores_letter_case() {
        let modifiers = [Modifier::Alt, Modifier::Shift, Modifier::Alt];
        let combo = Combo::new(modifiers, Key::Char('X')).unwrap();
        assert_eq!(combo.modifiers(), [Modifier::Alt, Modifier::Shift]);
        assert_eq!(combo.key(), Key::Char('x'));
    }

    #[test]
    fn new_rejects_a_modifier_repeated_as_the_key() {
        let rejected = Combo::new([Modifier::Shift], Key::Modifier(Modifier::Shift));
        assert!(matches!(rejected, Err(Error::InvalidCombo(text)) if text == "shift+shift"));
    }

    #[test]
    fn press_accepts_text_combos_and_keys() {
        let expected = combo("ctrl+t");
        assert_eq!("ctrl+t".into_combo().unwrap(), expected);
        assert_eq!(String::from("ctrl+t").into_combo().unwrap(), expected);
        assert_eq!((&String::from("ctrl+t")).into_combo().unwrap(), expected);
        assert_eq!((&expected).into_combo().unwrap(), expected);
        assert_eq!(expected.clone().into_combo().unwrap(), expected);
        assert_eq!(Key::Char('T').into_combo().unwrap(), combo("t"));
        assert!("ctrl+".into_combo().is_err());
    }

    #[test]
    fn display_writes_what_parse_reads_back() {
        let texts = [
            "ctrl+shift+t",
            "alt+f4",
            "ctrl+space",
            "ctrl++",
            "+",
            "super+enter",
            "shift+pageup",
            "ctrl+é",
            "escape",
            "super",
        ];
        for text in texts {
            let parsed = combo(text);
            assert_eq!(parsed.to_string(), text);
            assert_eq!(combo(&parsed.to_string()), parsed);
        }
    }

    #[test]
    fn rejects_unknown_empty_and_repeated_parts() {
        for text in [
            "",
            "ctrl+",
            "ctrl++t",
            "++",
            "hyper+t",
            "f0",
            "f25",
            "ctrl+nope",
            "shift+shift",
        ] {
            assert!(text.parse::<Combo>().is_err(), "{text:?} parsed");
        }
    }
}
