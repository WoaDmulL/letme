use std::thread;
use std::time::{Duration, Instant};

use crate::backend::{
    self, Backends, Clipboard, Direction, Focus, Keeper, Keyboard, Pointer, timing,
};
use crate::{
    Button, Capability, Combo, Content, Error, Insert, IntoCombo, Key, Named, Options, Result,
    TEXT_MIME, Window,
};

/// The most characters [`Insert::Auto`] types. Each typed character goes through the app's
/// key handling, where an editor can indent or close a bracket, so longer text is pasted.
const INSERT_TYPE_LIMIT: usize = 64;

/// A session you own, with the same functions as [`LetMe`](crate::LetMe). Their docs are on
/// `LetMe`.
///
/// ```no_run
/// let mut session = letme::Session::connect()?;
/// session.type_text("hello\n")?;
/// # Ok::<(), letme::Error>(())
/// ```
pub struct Session {
    backends: Backends,
    modifier_release: Duration,
}

impl Session {
    /// Picks the first backend that works, for each capability on its own, with
    /// [`Options::from_env`].
    pub fn connect() -> Result<Self> {
        Self::connect_with(&Options::from_env())
    }

    /// [`Session::connect`] with `options` in place of the environment's.
    pub fn connect_with(options: &Options) -> Result<Self> {
        Ok(Self {
            backends: backend::connect(options)?,
            modifier_release: options.modifier_release,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_backends(backends: Backends) -> Self {
        Self {
            backends,
            modifier_release: timing::MODIFIER_RELEASE,
        }
    }

    #[must_use]
    pub fn can(&self, capability: Capability) -> bool {
        match capability {
            Capability::Keyboard => self.backends.keyboard.is_some(),
            Capability::Pointer => self.backends.pointer.is_some(),
            Capability::Focus => self.backends.focus.is_some(),
            Capability::Clipboard => self.backends.clipboard.is_some(),
        }
    }

    pub fn type_text(&mut self, text: &str) -> Result<()> {
        self.wait_for_modifiers()?;
        self.type_now(text)
    }

    pub fn press(&mut self, combo: impl IntoCombo) -> Result<()> {
        let combo = combo.into_combo()?;
        self.wait_for_modifiers()?;
        self.press_now(&combo)
    }

    pub fn paste(&mut self, text: &str) -> Result<()> {
        let combo = self.paste_combo()?;
        self.paste_with(text, combo)
    }

    pub fn paste_with(&mut self, text: &str, combo: impl IntoCombo) -> Result<()> {
        let combo = combo.into_combo()?;
        self.wait_for_modifiers()?;
        self.paste_now(text, &combo)
    }

    pub fn insert(&mut self, text: &str) -> Result<()> {
        self.insert_with(text, Insert::Auto)
    }

    pub fn insert_with(&mut self, text: &str, how: Insert) -> Result<()> {
        self.wait_for_modifiers()?;
        let keys = match how {
            Insert::Auto if self.auto_types(text)? => return self.type_now(text),
            Insert::Type => return self.type_now(text),
            Insert::Auto | Insert::Paste => None,
            Insert::PasteWith(combo) => Some(combo),
        };
        self.paste_and_restore(text, keys)
    }

    pub fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        self.pointer()?.move_to(x, y)
    }

    pub fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.pointer()?.move_by(dx, dy)
    }

    pub fn click(&mut self, button: Button) -> Result<()> {
        self.wait_for_modifiers()?;
        let pointer = self.pointer()?;
        pointer.button(button, Direction::Press)?;
        pointer.button(button, Direction::Release)
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.wait_for_modifiers()?;
        self.pointer()?.scroll(dx, dy)
    }

    pub fn focus(&mut self, window: Window) -> Result<()> {
        self.focus_backend()?.focus(window)
    }

    pub fn copy(&mut self, content: Content) -> Result<()> {
        self.clipboard()?.write(content)
    }

    pub fn copy_text(&mut self, text: &str) -> Result<()> {
        self.copy(Content::text(text))
    }

    pub fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        self.clipboard()?.read(mime)
    }

    pub fn read_text(&mut self) -> Result<Option<String>> {
        let data = self.read(TEXT_MIME)?;
        Ok(data.map(|data| String::from_utf8_lossy(&data).into_owned()))
    }

    pub fn clear_clipboard(&mut self) -> Result<()> {
        self.clipboard()?.restore(Vec::new())
    }

    pub fn keep_clipboard(&mut self) -> Result<()> {
        if let Some(keeper) = self.keeper()? {
            keeper(None);
        }
        Ok(())
    }

    pub fn keep_clipboard_for(&mut self, timeout: Duration) -> Result<bool> {
        let keeper = self.keeper()?;
        Ok(keeper.is_none_or(|keeper| keeper(Some(timeout))))
    }

    pub(crate) fn keeper(&mut self) -> Result<Option<Keeper>> {
        Ok(self.clipboard()?.keeper())
    }

    /// [`Session::type_text`] after the wait for held modifiers. Each verb waits once, before
    /// its first key.
    fn type_now(&mut self, text: &str) -> Result<()> {
        for piece in text.split_inclusive(['\n', '\t']) {
            let (plain, key) = split_off_key(piece);
            if !plain.is_empty() {
                self.keyboard()?.type_text(plain)?;
            }
            if let Some(key) = key {
                self.press_now(&Combo::from(Key::Named(key)))?;
            }
        }
        Ok(())
    }

    fn press_now(&mut self, combo: &Combo) -> Result<()> {
        let keyboard = self.keyboard()?;
        let modifiers = combo
            .modifiers()
            .iter()
            .map(|&modifier| Key::Modifier(modifier));
        let keys: Vec<Key> = modifiers.chain([combo.key()]).collect();
        let mut result = Ok(());
        let mut held = Vec::new();
        for key in keys {
            result = keyboard.key(key, Direction::Press);
            if result.is_err() {
                break;
            }
            held.push(key);
        }
        for key in held.into_iter().rev() {
            result = result.and(keyboard.key(key, Direction::Release));
        }
        result
    }

    fn auto_types(&mut self, text: &str) -> Result<bool> {
        let short = text.chars().count() <= INSERT_TYPE_LIMIT && !text.contains(['\n', '\t']);
        Ok(short && self.keyboard()?.can_type(text)?)
    }

    /// Pastes `text` with `keys`, or else the focused window's, then puts back what the
    /// clipboard held.
    fn paste_and_restore(&mut self, text: &str, keys: Option<Combo>) -> Result<()> {
        let saved = self.clipboard()?.save()?;
        let combo = match keys {
            Some(combo) => combo,
            None => self.paste_combo()?,
        };
        let pasted = self.paste_now(text, &combo);
        let restored = self.clipboard()?.restore(saved);
        pasted.and(restored)
    }

    fn paste_now(&mut self, text: &str, combo: &Combo) -> Result<()> {
        self.copy(Content::text(text))?;
        thread::sleep(timing::CLIPBOARD_SETTLE);
        self.press_now(combo)?;
        self.clipboard()?.wait_for_reader(timing::PASTE_READ);
        Ok(())
    }

    fn wait_for_modifiers(&mut self) -> Result<()> {
        let Some(keyboard) = self.backends.keyboard.as_deref_mut() else {
            return Ok(());
        };
        let deadline = timing::deadline(self.modifier_release);
        while keyboard.modifiers_held()? {
            if Instant::now() >= deadline {
                return Err(Error::ModifierHeld);
            }
            thread::sleep(timing::MODIFIER_POLL);
        }
        Ok(())
    }

    fn paste_combo(&mut self) -> Result<Combo> {
        let focused = match self.backends.keyboard.as_deref_mut() {
            Some(keyboard) => keyboard.paste_combo()?,
            None => None,
        };
        Ok(focused.unwrap_or_else(backend::paste_combo))
    }

    fn keyboard(&mut self) -> Result<&mut (dyn Keyboard + 'static)> {
        let keyboard = self.backends.keyboard.as_deref_mut();
        keyboard.ok_or(Error::Unsupported(Capability::Keyboard))
    }

    fn pointer(&mut self) -> Result<&mut (dyn Pointer + 'static)> {
        let pointer = self.backends.pointer.as_deref_mut();
        pointer.ok_or(Error::Unsupported(Capability::Pointer))
    }

    fn focus_backend(&mut self) -> Result<&mut (dyn Focus + 'static)> {
        let focus = self.backends.focus.as_deref_mut();
        focus.ok_or(Error::Unsupported(Capability::Focus))
    }

    fn clipboard(&mut self) -> Result<&mut (dyn Clipboard + 'static)> {
        let clipboard = self.backends.clipboard.as_deref_mut();
        clipboard.ok_or(Error::Unsupported(Capability::Clipboard))
    }
}

/// A `\r\n` line ending is one Enter, as `\n` is.
fn split_off_key(piece: &str) -> (&str, Option<Named>) {
    if let Some(plain) = piece
        .strip_suffix("\r\n")
        .or_else(|| piece.strip_suffix('\n'))
    {
        (plain, Some(Named::Enter))
    } else if let Some(plain) = piece.strip_suffix('\t') {
        (plain, Some(Named::Tab))
    } else {
        (piece, None)
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("keyboard", &self.can(Capability::Keyboard))
            .field("pointer", &self.can(Capability::Pointer))
            .field("focus", &self.can(Capability::Focus))
            .field("clipboard", &self.can(Capability::Clipboard))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Modifier;
    use crate::backend::fake::{self, Event, FakeKeyboard, Log};

    const CONTROL: Key = Key::Modifier(Modifier::Control);
    const SHIFT: Key = Key::Modifier(Modifier::Shift);
    const T: Key = Key::Char('t');

    fn session() -> (Session, Log) {
        let log = Log::default();
        (Session::from_backends(fake::backends(&log)), log)
    }

    fn session_without_backends() -> Session {
        Session::from_backends(Backends::default())
    }

    fn taps(key: Key) -> [Event; 2] {
        [Event::Down(key), Event::Up(key)]
    }

    #[test]
    fn press_releases_in_reverse() {
        let (mut session, log) = session();
        session.press("ctrl+shift+t").unwrap();
        let expected = [
            Event::Down(CONTROL),
            Event::Down(SHIFT),
            Event::Down(T),
            Event::Up(T),
            Event::Up(SHIFT),
            Event::Up(CONTROL),
        ];
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn press_releases_what_it_held_when_a_key_fails() {
        let log = Log::default();
        let backends = Backends {
            keyboard: Some(Box::new(FakeKeyboard::refusing(&log, T))),
            ..fake::backends(&log)
        };
        let mut session = Session::from_backends(backends);
        assert!(session.press("ctrl+shift+t").is_err());
        let expected = [
            Event::Down(CONTROL),
            Event::Down(SHIFT),
            Event::Up(SHIFT),
            Event::Up(CONTROL),
        ];
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn press_takes_a_single_key() {
        let (mut session, log) = session();
        session.press(Key::Named(Named::Escape)).unwrap();
        assert_eq!(log.events(), taps(Key::Named(Named::Escape)));
    }

    #[test]
    fn a_windows_line_ending_is_one_enter() {
        let (mut session, log) = session();
        session.type_text("a\r\nb").unwrap();
        let expected: Vec<Event> = [Key::Char('a'), Key::Named(Named::Enter), Key::Char('b')]
            .into_iter()
            .flat_map(taps)
            .collect();
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn type_text_presses_enter_and_tab_for_their_characters() {
        let (mut session, log) = session();
        session.type_text("a\tb\n").unwrap();
        let expected: Vec<Event> = [
            Key::Char('a'),
            Key::Named(Named::Tab),
            Key::Char('b'),
            Key::Named(Named::Enter),
        ]
        .into_iter()
        .flat_map(taps)
        .collect();
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn paste_writes_the_clipboard_before_pressing_the_paste_keys() {
        let (mut session, log) = session();
        session.paste("hello").unwrap();
        let combo = backend::paste_combo();
        let modifier = Key::Modifier(combo.modifiers()[0]);
        let expected = [
            Event::Copy(Content::text("hello")),
            Event::Down(modifier),
            Event::Down(combo.key()),
            Event::Up(combo.key()),
            Event::Up(modifier),
        ];
        assert_eq!(log.events(), expected);
    }

    fn paste_keys(combo: &Combo) -> Vec<Event> {
        let modifiers: Vec<Key> = combo
            .modifiers()
            .iter()
            .map(|&m| Key::Modifier(m))
            .collect();
        let mut events: Vec<Event> = modifiers.iter().map(|&key| Event::Down(key)).collect();
        events.extend(taps(combo.key()));
        events.extend(modifiers.iter().rev().map(|&key| Event::Up(key)));
        events
    }

    fn session_with(keyboard: FakeKeyboard, log: &Log) -> Session {
        Session::from_backends(Backends {
            keyboard: Some(Box::new(keyboard)),
            ..fake::backends(log)
        })
    }

    #[test]
    fn paste_with_presses_the_keys_it_is_given() {
        let (mut session, log) = session();
        session.paste_with("hi", "ctrl+shift+v").unwrap();
        let combo: Combo = "ctrl+shift+v".parse().unwrap();
        let mut expected = vec![Event::Copy(Content::text("hi"))];
        expected.extend(paste_keys(&combo));
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn paste_presses_the_keys_the_focused_window_pastes_with() {
        let log = Log::default();
        let combo: Combo = "ctrl+shift+v".parse().unwrap();
        let keyboard = FakeKeyboard::pasting_with(&log, combo.clone());
        let mut session = session_with(keyboard, &log);
        session.paste("hi").unwrap();
        assert_eq!(log.events()[1..], paste_keys(&combo));
    }

    #[test]
    fn insert_types_short_text() {
        let (mut session, log) = session();
        session.insert("hi").unwrap();
        let expected: Vec<Event> = [Key::Char('h'), Key::Char('i')]
            .into_iter()
            .flat_map(taps)
            .collect();
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn insert_pastes_what_typing_would_change_then_puts_the_clipboard_back() {
        let too_long = "a".repeat(INSERT_TYPE_LIMIT + 1);
        for text in [too_long.as_str(), "two\nlines", "a\ttab"] {
            let (mut session, log) = session();
            session.copy(Content::png(vec![1])).unwrap();
            session.insert(text).unwrap();
            let mut expected = vec![
                Event::Copy(Content::png(vec![1])),
                Event::Copy(Content::text(text)),
            ];
            expected.extend(paste_keys(&backend::paste_combo()));
            expected.push(Event::Restore(vec![Content::png(vec![1])]));
            assert_eq!(log.events(), expected, "{text:?}");
        }
    }

    #[test]
    fn insert_pastes_a_character_the_keyboard_cannot_type() {
        let log = Log::default();
        let mut session = session_with(FakeKeyboard::unable_to_type(&log, 'é'), &log);
        session.insert("é").unwrap();
        assert_eq!(log.events()[0], Event::Copy(Content::text("é")));
        assert_eq!(log.events().last(), Some(&Event::Restore(Vec::new())));
    }

    #[test]
    fn insert_with_type_types_long_text_on_several_lines() {
        let (mut session, log) = session();
        let text = format!("{}\nb", "a".repeat(INSERT_TYPE_LIMIT));
        session.insert_with(&text, Insert::Type).unwrap();
        let mut keys = vec![Key::Char('a'); INSERT_TYPE_LIMIT];
        keys.extend([Key::Named(Named::Enter), Key::Char('b')]);
        let expected: Vec<Event> = keys.into_iter().flat_map(taps).collect();
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn insert_with_paste_pastes_short_text_then_puts_the_clipboard_back() {
        let (mut session, log) = session();
        session.copy(Content::png(vec![1])).unwrap();
        session.insert_with("hi", Insert::Paste).unwrap();
        let mut expected = vec![
            Event::Copy(Content::png(vec![1])),
            Event::Copy(Content::text("hi")),
        ];
        expected.extend(paste_keys(&backend::paste_combo()));
        expected.push(Event::Restore(vec![Content::png(vec![1])]));
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn insert_with_paste_uses_the_keys_the_focused_window_pastes_with() {
        let log = Log::default();
        let combo: Combo = "ctrl+shift+v".parse().unwrap();
        let keyboard = FakeKeyboard::pasting_with(&log, combo.clone());
        let mut session = session_with(keyboard, &log);
        session.insert_with("hi", Insert::Paste).unwrap();
        assert_eq!(log.events()[1..log.events().len() - 1], paste_keys(&combo));
    }

    #[test]
    fn insert_with_paste_with_presses_the_keys_it_is_given_then_puts_the_clipboard_back() {
        let (mut session, log) = session();
        let combo: Combo = "shift+insert".parse().unwrap();
        session
            .insert_with("hi", Insert::PasteWith(combo.clone()))
            .unwrap();
        let mut expected = vec![Event::Copy(Content::text("hi"))];
        expected.extend(paste_keys(&combo));
        expected.push(Event::Restore(Vec::new()));
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn insert_with_auto_types_up_to_the_limit_on_one_line_and_pastes_the_rest() {
        let at_limit = "a".repeat(INSERT_TYPE_LIMIT);
        let over_limit = "a".repeat(INSERT_TYPE_LIMIT + 1);
        let cases = [
            (at_limit.as_str(), false),
            (over_limit.as_str(), true),
            ("two\nlines", true),
            ("a\ttab", true),
        ];
        for (text, pastes) in cases {
            let (mut session, log) = session();
            session.insert_with(text, Insert::Auto).unwrap();
            let pasted = log.events().contains(&Event::Copy(Content::text(text)));
            assert_eq!(pasted, pastes, "{text:?}");
        }
    }

    #[test]
    fn insert_with_auto_pastes_a_character_the_keyboard_cannot_type() {
        let log = Log::default();
        let mut session = session_with(FakeKeyboard::unable_to_type(&log, 'é'), &log);
        session.insert_with("é", Insert::Auto).unwrap();
        assert_eq!(log.events()[0], Event::Copy(Content::text("é")));
    }

    #[test]
    fn insert_with_waits_for_the_modifiers_before_it_types_or_pastes() {
        let ways = [
            Insert::Auto,
            Insert::Type,
            Insert::Paste,
            Insert::PasteWith(backend::paste_combo()),
        ];
        for how in ways {
            let log = Log::default();
            let mut session = Session {
                modifier_release: Duration::ZERO,
                ..session_with(FakeKeyboard::holding_a_modifier(&log, usize::MAX), &log)
            };
            let result = session.insert_with(&"a".repeat(100), how.clone());
            assert!(matches!(result, Err(Error::ModifierHeld)), "{how:?}");
            assert_eq!(log.events(), [], "{how:?}");
        }
    }

    #[test]
    fn clear_clipboard_empties_the_clipboard_and_the_session_stays_usable() {
        let (mut session, log) = session();
        session.copy_text("secret").unwrap();
        session.clear_clipboard().unwrap();
        assert_eq!(log.events().last(), Some(&Event::Restore(Vec::new())));
        assert_eq!(session.read_text().unwrap(), None);
        session.copy_text("next").unwrap();
        assert_eq!(session.read_text().unwrap().as_deref(), Some("next"));
    }

    #[test]
    fn keep_clipboard_for_returns_true_at_once_where_the_system_keeps_the_clipboard() {
        let (mut session, _) = session();
        session.copy_text("kept").unwrap();
        assert!(session.keep_clipboard_for(Duration::MAX).unwrap());
    }

    #[test]
    fn keys_wait_until_the_user_lets_go_of_the_modifiers() {
        let log = Log::default();
        let mut session = session_with(FakeKeyboard::holding_a_modifier(&log, 3), &log);
        session.press("a").unwrap();
        assert_eq!(log.events(), taps(Key::Char('a')));
    }

    #[test]
    fn a_verb_asks_once_whether_a_modifier_is_held() {
        let log = Log::default();
        let keyboard = FakeKeyboard::new(&log);
        let checks = keyboard.modifier_checks();
        let mut session = session_with(keyboard, &log);
        session.type_text("one\ntwo\tthree").unwrap();
        session.insert("two\nlines").unwrap();
        assert_eq!(checks.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    #[test]
    fn a_modifier_held_past_the_wait_fails_before_any_key() {
        let log = Log::default();
        let mut session = session_with(FakeKeyboard::holding_a_modifier(&log, usize::MAX), &log);
        let result = session.type_text("a");
        assert!(matches!(result, Err(Error::ModifierHeld)), "{result:?}");
        assert_eq!(log.events(), []);
    }

    #[test]
    fn keys_wait_for_the_modifiers_only_as_long_as_the_options_say() {
        let log = Log::default();
        let keyboard = FakeKeyboard::holding_a_modifier(&log, 3);
        let checks = keyboard.modifier_checks();
        let mut session = Session {
            modifier_release: Duration::ZERO,
            ..session_with(keyboard, &log)
        };
        assert!(matches!(session.press("a"), Err(Error::ModifierHeld)));
        assert_eq!(checks.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(log.events(), []);
    }

    #[test]
    fn a_modifier_held_past_the_wait_leaves_the_clipboard_alone() {
        let log = Log::default();
        let mut session = session_with(FakeKeyboard::holding_a_modifier(&log, usize::MAX), &log);
        assert!(matches!(session.paste("a"), Err(Error::ModifierHeld)));
        assert!(matches!(
            session.insert(&"a".repeat(100)),
            Err(Error::ModifierHeld)
        ));
        assert_eq!(log.events(), []);
    }

    #[test]
    fn click_presses_then_releases_the_button() {
        let (mut session, log) = session();
        session.click(Button::Right).unwrap();
        let expected = [Event::Press(Button::Right), Event::Release(Button::Right)];
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn pointer_and_focus_calls_reach_their_backend() {
        let (mut session, log) = session();
        session.move_to(640, 400).unwrap();
        session.move_by(-5, 10).unwrap();
        session.scroll(0, 3).unwrap();
        session.focus(Window::class("firefox")).unwrap();
        let expected = [
            Event::MoveTo(640, 400),
            Event::MoveBy(-5, 10),
            Event::Scroll(0, 3),
            Event::Focus(Window::class("firefox")),
        ];
        assert_eq!(log.events(), expected);
    }

    #[test]
    fn read_returns_only_the_type_that_was_copied() {
        let (mut session, _) = session();
        session.copy(Content::png(vec![1, 2, 3])).unwrap();
        assert_eq!(session.read(crate::PNG_MIME).unwrap(), Some(vec![1, 2, 3]));
        assert_eq!(session.read_text().unwrap(), None);
    }

    #[test]
    fn read_text_replaces_invalid_utf8() {
        let (mut session, _) = session();
        session
            .copy(Content::new(TEXT_MIME, vec![b'a', 0xFF]))
            .unwrap();
        assert_eq!(session.read_text().unwrap().as_deref(), Some("a\u{FFFD}"));
    }

    #[test]
    fn copy_text_round_trips() {
        let (mut session, _) = session();
        session.copy_text("héllo 🎉").unwrap();
        assert_eq!(session.read_text().unwrap().as_deref(), Some("héllo 🎉"));
    }

    #[test]
    fn can_reports_which_backends_exist() {
        let (session, _) = session();
        assert!(session.can(Capability::Clipboard));
        assert!(!session_without_backends().can(Capability::Clipboard));
    }

    #[test]
    fn every_verb_without_its_backend_is_unsupported() {
        let mut session = session_without_backends();
        let unsupported = |result: Result<()>, capability| {
            assert!(matches!(result, Err(Error::Unsupported(found)) if found == capability));
        };
        unsupported(session.type_text("a"), Capability::Keyboard);
        unsupported(session.press("ctrl+t"), Capability::Keyboard);
        unsupported(session.paste("a"), Capability::Clipboard);
        unsupported(session.move_to(0, 0), Capability::Pointer);
        unsupported(session.click(Button::Left), Capability::Pointer);
        unsupported(session.focus(Window::pid(1)), Capability::Focus);
        unsupported(session.copy_text("a"), Capability::Clipboard);
        unsupported(session.insert_with("a", Insert::Type), Capability::Keyboard);
        unsupported(
            session.insert_with("a", Insert::Paste),
            Capability::Clipboard,
        );
        unsupported(session.clear_clipboard(), Capability::Clipboard);
        let kept = session.keep_clipboard_for(Duration::ZERO).map(drop);
        unsupported(kept, Capability::Clipboard);
    }
}
