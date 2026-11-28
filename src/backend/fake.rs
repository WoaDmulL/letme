use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::{Backends, Clipboard, Direction, Focus, Keyboard, Pointer};
use crate::{Button, Capability, Combo, Content, Error, Key, Result, Window};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Down(Key),
    Up(Key),
    MoveTo(i32, i32),
    MoveBy(i32, i32),
    Press(Button),
    Release(Button),
    Scroll(i32, i32),
    Focus(Window),
    Copy(Content),
    Restore(Vec<Content>),
}

/// Every fake writes to the same log, so a test sees the order across capabilities.
#[derive(Debug, Clone, Default)]
pub(crate) struct Log(Arc<Mutex<Vec<Event>>>);

impl Log {
    pub(crate) fn events(&self) -> Vec<Event> {
        self.0.lock().unwrap().clone()
    }

    fn push(&self, event: Event) {
        self.0.lock().unwrap().push(event);
    }
}

pub(crate) fn backends(log: &Log) -> Backends {
    Backends {
        keyboard: Some(Box::new(FakeKeyboard::new(log))),
        pointer: Some(Box::new(FakePointer { log: log.clone() })),
        focus: Some(Box::new(FakeFocus { log: log.clone() })),
        clipboard: Some(Box::new(FakeClipboard {
            log: log.clone(),
            contents: Vec::new(),
        })),
    }
}

pub(crate) struct FakeKeyboard {
    log: Log,
    refuse: Option<Key>,
    /// How many more times the user still holds a modifier when asked.
    held: usize,
    /// How many times `letme` asked.
    checks: Arc<AtomicUsize>,
    untypeable: Option<char>,
    paste: Option<Combo>,
}

impl FakeKeyboard {
    pub(crate) fn new(log: &Log) -> Self {
        Self {
            log: log.clone(),
            refuse: None,
            held: 0,
            checks: Arc::default(),
            untypeable: None,
            paste: None,
        }
    }

    /// The count of the times `letme` asks whether a modifier is held.
    pub(crate) fn modifier_checks(&self) -> Arc<AtomicUsize> {
        Arc::clone(&self.checks)
    }

    /// Fails when `key` goes down, as a backend does when a key is missing from the layout.
    pub(crate) fn refusing(log: &Log, key: Key) -> Self {
        Self {
            refuse: Some(key),
            ..Self::new(log)
        }
    }

    /// The user holds a modifier for the next `checks` times `letme` asks.
    pub(crate) fn holding_a_modifier(log: &Log, checks: usize) -> Self {
        Self {
            held: checks,
            ..Self::new(log)
        }
    }

    /// Cannot type `char`, as a backend limited to the layout's characters.
    pub(crate) fn unable_to_type(log: &Log, char: char) -> Self {
        Self {
            untypeable: Some(char),
            ..Self::new(log)
        }
    }

    /// The focused window pastes with `combo`.
    pub(crate) fn pasting_with(log: &Log, combo: Combo) -> Self {
        Self {
            paste: Some(combo),
            ..Self::new(log)
        }
    }
}

impl Keyboard for FakeKeyboard {
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        if direction == Direction::Press && self.refuse == Some(key) {
            return Err(Error::Unsupported(Capability::Keyboard));
        }
        self.log.push(match direction {
            Direction::Press => Event::Down(key),
            Direction::Release => Event::Up(key),
        });
        Ok(())
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        for char in text.chars() {
            self.key(Key::Char(char), Direction::Press)?;
            self.key(Key::Char(char), Direction::Release)?;
        }
        Ok(())
    }

    fn modifiers_held(&mut self) -> Result<bool> {
        self.checks.fetch_add(1, Ordering::Relaxed);
        let held = self.held > 0;
        self.held = self.held.saturating_sub(1);
        Ok(held)
    }

    fn can_type(&mut self, text: &str) -> Result<bool> {
        Ok(self.untypeable.is_none_or(|char| !text.contains(char)))
    }

    fn paste_combo(&mut self) -> Result<Option<Combo>> {
        Ok(self.paste.clone())
    }
}

struct FakePointer {
    log: Log,
}

impl Pointer for FakePointer {
    fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        self.log.push(Event::MoveTo(x, y));
        Ok(())
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.log.push(Event::MoveBy(dx, dy));
        Ok(())
    }

    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        self.log.push(match direction {
            Direction::Press => Event::Press(button),
            Direction::Release => Event::Release(button),
        });
        Ok(())
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.log.push(Event::Scroll(dx, dy));
        Ok(())
    }
}

struct FakeFocus {
    log: Log,
}

impl Focus for FakeFocus {
    fn focus(&mut self, window: Window) -> Result<()> {
        self.log.push(Event::Focus(window));
        Ok(())
    }
}

struct FakeClipboard {
    log: Log,
    contents: Vec<Content>,
}

impl Clipboard for FakeClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        self.log.push(Event::Copy(content.clone()));
        self.contents = vec![content];
        Ok(())
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        let content = self.contents.iter().find(|content| content.mime() == mime);
        Ok(content.map(|content| content.data().to_vec()))
    }

    fn save(&mut self) -> Result<Vec<Content>> {
        Ok(self.contents.clone())
    }

    fn restore(&mut self, saved: Vec<Content>) -> Result<()> {
        self.log.push(Event::Restore(saved.clone()));
        self.contents = saved;
        Ok(())
    }
}
