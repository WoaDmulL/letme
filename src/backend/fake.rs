use std::sync::{Arc, Mutex};

use super::{Backends, Clipboard, Direction, Focus, Keyboard, Pointer};
use crate::{Button, Capability, Content, Error, Key, Result, Window};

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
            content: None,
        })),
    }
}

pub(crate) struct FakeKeyboard {
    log: Log,
    refuse: Option<Key>,
}

impl FakeKeyboard {
    pub(crate) fn new(log: &Log) -> Self {
        Self {
            log: log.clone(),
            refuse: None,
        }
    }

    /// Fails when `key` goes down, as a backend does when a key is missing from the layout.
    pub(crate) fn refusing(log: &Log, key: Key) -> Self {
        Self {
            log: log.clone(),
            refuse: Some(key),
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
    content: Option<Content>,
}

impl Clipboard for FakeClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        self.log.push(Event::Copy(content.clone()));
        self.content = Some(content);
        Ok(())
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        let content = self
            .content
            .as_ref()
            .filter(|content| content.mime() == mime);
        Ok(content.map(|content| content.data().to_vec()))
    }
}
