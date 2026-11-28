//! The statements of a keymap's text that say which keysyms each key types: key codes and their
//! aliases, key types, the virtual modifiers the compatibility map sets, each key's keysyms per
//! group, and the modifier map. Every other statement is skipped, so a keymap from a newer
//! libxkbcommon still reads.

use crate::proto::keysym::keysym_from_name;

#[derive(Debug, Default)]
pub(super) struct Parsed {
    /// Key name and XKB keycode.
    pub(super) keycodes: Vec<(String, u32)>,
    /// Alias and the key name it stands for.
    pub(super) aliases: Vec<(String, String)>,
    /// Virtual modifiers declared with a mapping, such as `Hyper=0x4000`.
    pub(super) virtual_modifiers: Vec<(String, Vec<Term>)>,
    pub(super) types: Vec<Type>,
    /// A keysym and the virtual modifier its key gets, from an `interpret` statement.
    pub(super) interprets: Vec<(u32, String)>,
    pub(super) keys: Vec<Key>,
    /// A real modifier and the names of its keys.
    pub(super) modifier_map: Vec<(String, Vec<String>)>,
}

/// One part of a modifier expression such as `Shift+LevelThree`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Term {
    Name(String),
    Mask(u32),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Type {
    pub(super) name: String,
    pub(super) modifiers: Vec<Term>,
    /// The modifiers that select a level, and the level, counted from 0.
    pub(super) map: Vec<(Vec<Term>, usize)>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Key {
    pub(super) name: String,
    /// The group a type is for, counted from 0, or `None` for every group.
    pub(super) types: Vec<(Option<usize>, String)>,
    /// Each group's keysym per level, by group. A level with no keysym or several is `None`.
    pub(super) groups: Vec<(usize, Vec<Option<u32>>)>,
}

/// `None` when the text holds no keys.
pub(super) fn parse(text: &str) -> Option<Parsed> {
    let mut cursor = Cursor::new(text);
    let mut parsed = Parsed::default();
    if cursor.eat_word("xkb_keymap") {
        cursor.eat_text();
        cursor.eat(b'{');
    }
    while cursor.peek().is_some() && !cursor.eat(b'}') {
        cursor.making_progress(|cursor| section(cursor, &mut parsed));
    }
    (!parsed.keycodes.is_empty() && !parsed.keys.is_empty()).then_some(parsed)
}

fn section(cursor: &mut Cursor<'_>, parsed: &mut Parsed) {
    let Some(kind) = cursor.word() else {
        cursor.skip_statement();
        return;
    };
    cursor.eat_text();
    if !cursor.eat(b'{') {
        cursor.skip_statement();
        return;
    }
    let statement: fn(&mut Cursor<'_>, &mut Parsed) = match kind {
        "xkb_keycodes" => keycodes_statement,
        "xkb_types" => types_statement,
        "xkb_compatibility" | "xkb_compat" | "xkb_compatibility_map" => compat_statement,
        "xkb_symbols" => symbols_statement,
        _ => |other, _| other.skip_statement(),
    };
    block(cursor, |cursor| statement(cursor, parsed));
    cursor.eat(b';');
}

/// Runs `statement` until the `}` that ends the block, and takes that `}`.
fn block<'a>(cursor: &mut Cursor<'a>, mut statement: impl FnMut(&mut Cursor<'a>)) {
    while cursor.peek().is_some() && !cursor.eat(b'}') {
        cursor.making_progress(&mut statement);
    }
}

fn keycodes_statement(cursor: &mut Cursor<'_>, parsed: &mut Parsed) {
    if let Some(name) = cursor.key_name() {
        if cursor.eat(b'=') {
            if let Some(code) = cursor.word().and_then(number) {
                parsed.keycodes.push((name.to_owned(), code));
            }
        }
    } else if cursor.eat_word("alias") {
        let alias = cursor.key_name();
        cursor.eat(b'=');
        if let (Some(alias), Some(name)) = (alias, cursor.key_name()) {
            parsed.aliases.push((alias.to_owned(), name.to_owned()));
        }
    }
    cursor.skip_statement();
}

fn types_statement(cursor: &mut Cursor<'_>, parsed: &mut Parsed) {
    if cursor.eat_word("virtual_modifiers") {
        virtual_modifiers(cursor, parsed);
    } else if cursor.eat_word("type") {
        let mut kind = Type {
            name: cursor.text().unwrap_or_default().to_owned(),
            ..Type::default()
        };
        if cursor.eat(b'{') {
            block(cursor, |cursor| type_statement(cursor, &mut kind));
        }
        parsed.types.push(kind);
    }
    cursor.skip_statement();
}

/// `virtual_modifiers NumLock,Alt,Hyper=0x4000;` keeps the mappings it gives.
fn virtual_modifiers(cursor: &mut Cursor<'_>, parsed: &mut Parsed) {
    while let Some(name) = cursor.word() {
        if cursor.eat(b'=') {
            let mapping = terms(cursor);
            parsed.virtual_modifiers.push((name.to_owned(), mapping));
        }
        if !cursor.eat(b',') {
            break;
        }
    }
}

fn type_statement(cursor: &mut Cursor<'_>, kind: &mut Type) {
    if cursor.eat_word("modifiers") && cursor.eat(b'=') {
        kind.modifiers = terms(cursor);
    } else if cursor.eat_word("map") && cursor.eat(b'[') {
        let modifiers = terms(cursor);
        cursor.eat(b']');
        cursor.eat(b'=');
        if let Some(level) = cursor.word().and_then(level) {
            kind.map.push((modifiers, level));
        }
    }
    cursor.skip_statement();
}

fn compat_statement(cursor: &mut Cursor<'_>, parsed: &mut Parsed) {
    if cursor.eat_word("virtual_modifiers") {
        virtual_modifiers(cursor, parsed);
    } else if cursor.eat_word("interpret") {
        let keysym = cursor.word().and_then(keysym);
        cursor.skip_to(b"{;");
        if cursor.eat(b'{') {
            let mut modifier = None;
            block(cursor, |cursor| interpret_statement(cursor, &mut modifier));
            if let (Some(keysym), Some(modifier)) = (keysym, modifier) {
                parsed.interprets.push((keysym, modifier));
            }
        }
    }
    cursor.skip_statement();
}

fn interpret_statement(cursor: &mut Cursor<'_>, modifier: &mut Option<String>) {
    if cursor.eat_word("virtualModifier") && cursor.eat(b'=') {
        *modifier = cursor.word().map(str::to_owned);
    }
    cursor.skip_statement();
}

fn symbols_statement(cursor: &mut Cursor<'_>, parsed: &mut Parsed) {
    if cursor.eat_word("key") {
        if let Some(name) = cursor.key_name() {
            let mut key = Key {
                name: name.to_owned(),
                ..Key::default()
            };
            if cursor.eat(b'{') {
                key_body(cursor, &mut key);
            }
            parsed.keys.push(key);
        }
    } else if cursor.eat_word("modifier_map") {
        if let Some(modifier) = cursor.word() {
            let keys = key_list(cursor);
            parsed.modifier_map.push((modifier.to_owned(), keys));
        }
    }
    cursor.skip_statement();
}

/// The items of `key <NAME> { … }`, separated by commas, up to and with the closing `}`.
fn key_body(cursor: &mut Cursor<'_>, key: &mut Key) {
    block(cursor, |cursor| key_item(cursor, key));
}

fn key_item(cursor: &mut Cursor<'_>, key: &mut Key) {
    if cursor.peek() == Some(Token::Punct(b'[')) {
        let group = key.groups.len();
        key.groups.push((group, levels(cursor)));
    } else if cursor.eat_word("symbols") {
        let group = cursor.group_index();
        if cursor.eat(b'=') {
            key.groups.push((group.unwrap_or(0), levels(cursor)));
        }
    } else if cursor.eat_word("type") {
        let group = cursor.group_index();
        cursor.eat(b'=');
        if let Some(name) = cursor.text() {
            key.types.push((group, name.to_owned()));
        }
    }
    cursor.skip_to(b",");
    cursor.eat(b',');
}

/// `[ a, A, { b, c }, NoSymbol ]`: one keysym per level.
fn levels(cursor: &mut Cursor<'_>) -> Vec<Option<u32>> {
    let mut levels = Vec::new();
    if !cursor.eat(b'[') {
        return levels;
    }
    while cursor.peek().is_some() && !cursor.eat(b']') {
        if cursor.eat(b'{') {
            cursor.skip_to(b"");
            cursor.eat(b'}');
            levels.push(None);
        } else if let Some(word) = cursor.word() {
            levels.push(keysym(word));
        } else {
            cursor.next();
        }
        cursor.eat(b',');
    }
    levels
}

/// `{ <LFSH>, <RTSH> }`: the key names, without keysyms.
fn key_list(cursor: &mut Cursor<'_>) -> Vec<String> {
    let mut keys = Vec::new();
    if !cursor.eat(b'{') {
        return keys;
    }
    while let Some(token) = cursor.next() {
        match token {
            Token::KeyName(name) => keys.push(name.to_owned()),
            Token::Punct(b'}') => break,
            Token::Word(_) | Token::Text(_) | Token::Punct(_) => {}
        }
    }
    keys
}

/// `Shift+Lock`, `none`, `0x4000`: the words up to the next other token.
fn terms(cursor: &mut Cursor<'_>) -> Vec<Term> {
    let mut terms = Vec::new();
    while let Some(word) = cursor.word() {
        terms.push(number(word).map_or_else(|| Term::Name(word.to_owned()), Term::Mask));
        if !cursor.eat(b'+') && !cursor.eat(b'|') {
            break;
        }
    }
    terms
}

/// `2` or `Level2`, counted from 0.
fn level(word: &str) -> Option<usize> {
    let digits = word
        .strip_prefix("Level")
        .or_else(|| word.strip_prefix("level"))
        .unwrap_or(word);
    let level: usize = digits.parse().ok()?;
    level.checked_sub(1)
}

/// A keysym's name, or its value as a number; 0 to 9 are the digits, as libxkbcommon reads them.
fn keysym(word: &str) -> Option<u32> {
    if !word.starts_with(|first: char| first.is_ascii_digit()) {
        return keysym_from_name(word);
    }
    let value = number(word)?;
    let digit = u32::from(b'0');
    Some(if value < 10 {
        digit.saturating_add(value)
    } else {
        value
    })
}

/// A decimal or `0x` hexadecimal number.
fn number(word: &str) -> Option<u32> {
    match word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None if word.bytes().all(|byte| byte.is_ascii_digit()) => word.parse().ok(),
        None => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    /// A name or a number.
    Word(&'a str),
    /// What stands between `<` and `>`.
    KeyName(&'a str),
    /// What stands between quotes, escapes kept.
    Text(&'a str),
    Punct(u8),
}

struct Cursor<'a> {
    tokens: Vec<Token<'a>>,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            tokens: tokens(text),
            at: 0,
        }
    }

    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.at).copied()
    }

    fn next(&mut self) -> Option<Token<'a>> {
        let token = self.peek()?;
        self.at = self.at.saturating_add(1);
        Some(token)
    }

    fn take<T>(&mut self, matches: impl FnOnce(Token<'a>) -> Option<T>) -> Option<T> {
        let value = matches(self.peek()?)?;
        self.at = self.at.saturating_add(1);
        Some(value)
    }

    fn eat(&mut self, punct: u8) -> bool {
        self.take(|token| (token == Token::Punct(punct)).then_some(()))
            .is_some()
    }

    fn eat_word(&mut self, word: &str) -> bool {
        self.take(|token| (token == Token::Word(word)).then_some(()))
            .is_some()
    }

    fn word(&mut self) -> Option<&'a str> {
        self.take(|token| match token {
            Token::Word(word) => Some(word),
            Token::KeyName(_) | Token::Text(_) | Token::Punct(_) => None,
        })
    }

    fn key_name(&mut self) -> Option<&'a str> {
        self.take(|token| match token {
            Token::KeyName(name) => Some(name),
            Token::Word(_) | Token::Text(_) | Token::Punct(_) => None,
        })
    }

    fn text(&mut self) -> Option<&'a str> {
        self.take(|token| match token {
            Token::Text(text) => Some(text),
            Token::Word(_) | Token::KeyName(_) | Token::Punct(_) => None,
        })
    }

    fn eat_text(&mut self) {
        self.text();
    }

    /// `[2]` or `[Group2]`, counted from 0; `None` without brackets.
    fn group_index(&mut self) -> Option<usize> {
        if !self.eat(b'[') {
            return None;
        }
        let word = self.word();
        self.eat(b']');
        let digits = word?.trim_start_matches(|letter: char| letter.is_ascii_alphabetic());
        digits.parse::<usize>().ok()?.checked_sub(1)
    }

    /// Skips up to and with the `;` that ends the statement, or up to the `}` that ends the
    /// block it is in.
    fn skip_statement(&mut self) {
        self.skip_to(b";");
        self.eat(b';');
    }

    /// Skips up to, not past, the first of `ends` outside brackets, or a bracket that closes one
    /// opened before.
    fn skip_to(&mut self, ends: &[u8]) {
        let mut depth = 0_usize;
        while let Some(token) = self.peek() {
            match token {
                Token::Punct(byte) if depth == 0 && ends.contains(&byte) => return,
                Token::Punct(b'{' | b'[' | b'(') => depth = depth.saturating_add(1),
                Token::Punct(b'}' | b']' | b')') if depth == 0 => return,
                Token::Punct(b'}' | b']' | b')') => depth = depth.saturating_sub(1),
                Token::Punct(_) | Token::Word(_) | Token::KeyName(_) | Token::Text(_) => {}
            }
            self.at = self.at.saturating_add(1);
        }
    }

    /// Runs `step`, and skips a token when it took none, so a token no statement expects cannot
    /// stop the reading.
    fn making_progress(&mut self, step: impl FnOnce(&mut Self)) {
        let before = self.at;
        step(self);
        if self.at == before {
            self.next();
        }
    }
}

fn tokens(text: &str) -> Vec<Token<'_>> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let next = at.saturating_add(1);
        let (token, end) = match byte {
            b'#' => (None, line_end(bytes, at)),
            b'/' if bytes.get(next) == Some(&b'/') => (None, line_end(bytes, at)),
            b'<' => enclosed(text, next, b'>', Token::KeyName),
            b'"' => enclosed(text, next, b'"', Token::Text),
            _ if byte.is_ascii_whitespace() => (None, next),
            _ if is_word_byte(byte) => word_token(text, at),
            _ => (Some(Token::Punct(byte)), next),
        };
        tokens.extend(token);
        at = end;
    }
    tokens
}

fn line_end(bytes: &[u8], from: usize) -> usize {
    let rest = bytes.get(from..).unwrap_or_default();
    let length = rest
        .iter()
        .position(|&byte| byte == b'\n')
        .unwrap_or(rest.len());
    from.saturating_add(length)
}

/// The token from `start` up to the byte `end`, and the position past that byte. A backslash
/// keeps the byte after it, so `"a\"b"` is one text.
fn enclosed<'a>(
    text: &'a str,
    start: usize,
    end: u8,
    token: fn(&'a str) -> Token<'a>,
) -> (Option<Token<'a>>, usize) {
    let bytes = text.as_bytes();
    let mut at = start;
    while let Some(&byte) = bytes.get(at) {
        if byte == end {
            return (text.get(start..at).map(token), at.saturating_add(1));
        }
        let step = if byte == b'\\' { 2 } else { 1 };
        at = at.saturating_add(step);
    }
    (None, bytes.len())
}

fn word_token(text: &str, start: usize) -> (Option<Token<'_>>, usize) {
    let rest = text.as_bytes().get(start..).unwrap_or_default();
    let length = rest
        .iter()
        .position(|&byte| !is_word_byte(byte))
        .unwrap_or(rest.len());
    let end = start.saturating_add(length);
    (text.get(start..end).map(Token::Word), end)
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: &str = r#"xkb_keymap {
xkb_keycodes "test" {
    minimum = 8;
    maximum = 255;
    <AE01> = 10;
    <AC01> = 38;
    <RALT> = 108;
    indicator 1 = "Caps Lock";
    alias <ALGR> = <RALT>;
};
xkb_types "test" {
    virtual_modifiers NumLock,LevelThree,Hyper=0x4000;
    type "FOUR_LEVEL" {
        modifiers= Shift+LevelThree;
        map[Shift]= 2;
        map[LevelThree]= Level3;
        map[Shift+LevelThree]= 4;
        level_name[1]= "Base";
    };
};
xkb_compatibility "test" {
    interpret.useModMapMods= AnyLevel;
    interpret ISO_Level3_Shift+AnyOf(all) {
        virtualModifier= LevelThree;
        action= SetMods(modifiers=LevelThree,clearLocks);
    };
    indicator "Caps Lock" { whichModState= locked; modifiers= Lock; };
};
xkb_symbols "test" {
    name[1]="English";
    key <AE01> { [ 1, exclam, 0x1000444, { a, b } ] };
    key <AC01> {
        type[Group2]= "FOUR_LEVEL",
        symbols[1]= [ a, A ],
        actions[1]= [ SetMods(modifiers=Shift), NoAction() ],
        symbols[Group2]= [ Cyrillic_ef, Cyrillic_EF, U20BD, NoSymbol ]
    };
    key <RALT> { type= "ONE_LEVEL", symbols[1]= [ ISO_Level3_Shift ] };
    // a comment
    modifier_map Mod5 { <RALT>, <LVL3> };
};
xkb_geometry "pc" { shape "NORM" { { [ 18, 18 ] } }; };
};"#;

    #[test]
    fn key_codes_and_aliases_are_read() {
        let parsed = parse(SMALL).unwrap();
        let names: Vec<(&str, u32)> = parsed
            .keycodes
            .iter()
            .map(|(name, code)| (name.as_str(), *code))
            .collect();
        assert_eq!(names, [("AE01", 10), ("AC01", 38), ("RALT", 108)]);
        assert_eq!(parsed.aliases, [("ALGR".to_owned(), "RALT".to_owned())]);
    }

    #[test]
    fn a_type_lists_its_modifiers_and_the_level_each_combination_selects() {
        let parsed = parse(SMALL).unwrap();
        let name = |name: &str| Term::Name(name.to_owned());
        let expected = Type {
            name: "FOUR_LEVEL".to_owned(),
            modifiers: vec![name("Shift"), name("LevelThree")],
            map: vec![
                (vec![name("Shift")], 1),
                (vec![name("LevelThree")], 2),
                (vec![name("Shift"), name("LevelThree")], 3),
            ],
        };
        assert_eq!(parsed.types, [expected]);
        let hyper = ("Hyper".to_owned(), vec![Term::Mask(0x4000)]);
        assert_eq!(parsed.virtual_modifiers, [hyper]);
    }

    #[test]
    fn an_interpret_gives_the_virtual_modifier_of_its_keysym() {
        let parsed = parse(SMALL).unwrap();
        assert_eq!(parsed.interprets, [(0xfe03, "LevelThree".to_owned())]);
    }

    #[test]
    fn a_key_has_its_keysyms_per_group_and_its_explicit_types() {
        let parsed = parse(SMALL).unwrap();
        let digit = &parsed.keys[0];
        let levels = vec![Some(0x31), Some(0x21), Some(0x0100_0444), None];
        assert_eq!(digit.groups, [(0, levels)]);
        let letter = &parsed.keys[1];
        assert_eq!(letter.types, [(Some(1), "FOUR_LEVEL".to_owned())]);
        let groups = [
            (0, vec![Some(0x61), Some(0x41)]),
            (1, vec![Some(0x6c6), Some(0x6e6), Some(0x0100_20bd), None]),
        ];
        assert_eq!(letter.groups, groups);
        assert_eq!(parsed.keys[2].types, [(None, "ONE_LEVEL".to_owned())]);
    }

    #[test]
    fn the_modifier_map_names_keys() {
        let parsed = parse(SMALL).unwrap();
        let keys = vec!["RALT".to_owned(), "LVL3".to_owned()];
        assert_eq!(parsed.modifier_map, [("Mod5".to_owned(), keys)]);
    }

    #[test]
    fn keysyms_are_names_digits_or_numbers() {
        assert_eq!(keysym("exclam"), Some(0x21));
        assert_eq!(keysym("7"), Some(0x37));
        assert_eq!(keysym("0x6c6"), Some(0x6c6));
        assert_eq!(keysym("65"), Some(65));
        assert_eq!(keysym("NoSymbol"), None);
    }

    #[test]
    fn a_text_with_no_keys_is_unreadable() {
        assert!(parse("").is_none());
        assert!(parse("xkb_keymap { xkb_keycodes { <A> = 9; }; };").is_none());
    }

    #[test]
    fn unexpected_tokens_are_skipped_not_looped_on() {
        let text = "xkb_keymap { ] ) xkb_keycodes { ] <A> = 9; }; xkb_symbols { ] key <A> { ], [ a ] }; };";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.keys.len(), 1);
    }

    #[test]
    fn an_unclosed_text_ends_the_tokens() {
        assert_eq!(tokens(r#"key "abc"#), [Token::Word("key")]);
        assert_eq!(
            tokens(r#""a\"b" x"#),
            [Token::Text(r#"a\"b"#), Token::Word("x")]
        );
    }
}
