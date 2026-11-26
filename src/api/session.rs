use std::thread;

use crate::backend::{self, Backends, Clipboard, Direction, Focus, Keyboard, Pointer, timing};
use crate::{Button, Capability, Content, Error, IntoCombo, Key, Named, Result, TEXT_MIME, Window};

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
}

impl Session {
    /// Picks the first backend that works, for each capability on its own.
    pub fn connect() -> Result<Self> {
        Ok(Self {
            backends: backend::connect()?,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_backends(backends: Backends) -> Self {
        Self { backends }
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
        for piece in text.split_inclusive(['\n', '\t']) {
            let (plain, key) = split_off_key(piece);
            if !plain.is_empty() {
                self.keyboard()?.type_text(plain)?;
            }
            if let Some(key) = key {
                self.press(Key::Named(key))?;
            }
        }
        Ok(())
    }

    pub fn press(&mut self, combo: impl IntoCombo) -> Result<()> {
        let combo = combo.into_combo()?;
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

    pub fn paste(&mut self, text: &str) -> Result<()> {
        self.copy(Content::text(text))?;
        thread::sleep(timing::CLIPBOARD_SETTLE);
        self.press(backend::paste_combo())?;
        self.clipboard()?.wait_for_reader(timing::PASTE_READ);
        Ok(())
    }

    pub fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        self.pointer()?.move_to(x, y)
    }

    pub fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.pointer()?.move_by(dx, dy)
    }

    pub fn click(&mut self, button: Button) -> Result<()> {
        let pointer = self.pointer()?;
        pointer.button(button, Direction::Press)?;
        pointer.button(button, Direction::Release)
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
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

/// Splits a trailing `\n` or `\t` from `piece` as the key that types it.
fn split_off_key(piece: &str) -> (&str, Option<Named>) {
    if let Some(plain) = piece.strip_suffix('\n') {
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
        let session = Session {
            backends: fake::backends(&log),
        };
        (session, log)
    }

    fn session_without_backends() -> Session {
        Session {
            backends: Backends::default(),
        }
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
        let mut session = Session { backends };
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
    }
}
