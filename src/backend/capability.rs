//! Each capability has its own trait, because one desktop can need a different backend for each.
//! On KDE, input uses the `RemoteDesktop` portal and the clipboard uses `ext-data-control-v1`.

use std::time::Duration;

use crate::{Button, Content, Key, Result, Window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Press,
    Release,
}

pub(crate) trait Keyboard: Send {
    fn key(&mut self, key: Key, direction: Direction) -> Result<()>;
    /// `text` holds no `\n` or `\t`: [`Session`](crate::Session) presses Enter and Tab itself.
    fn type_text(&mut self, text: &str) -> Result<()>;
}

pub(crate) trait Pointer: Send {
    fn move_to(&mut self, x: i32, y: i32) -> Result<()>;
    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()>;
    fn button(&mut self, button: Button, direction: Direction) -> Result<()>;
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()>;
}

pub(crate) trait Focus: Send {
    fn focus(&mut self, window: Window) -> Result<()>;
}

pub(crate) trait Clipboard: Send {
    fn write(&mut self, content: Content) -> Result<()>;
    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>>;

    /// Returns once an app has read what [`Clipboard::write`] put there, or after `timeout`.
    /// Where the process itself serves the clipboard (X11, Wayland), a paste must not end before
    /// the target app has asked for the data.
    fn wait_for_reader(&mut self, timeout: Duration) {
        let _ = timeout;
    }
}

#[derive(Default)]
pub(crate) struct Backends {
    pub(crate) keyboard: Option<Box<dyn Keyboard>>,
    pub(crate) pointer: Option<Box<dyn Pointer>>,
    pub(crate) focus: Option<Box<dyn Focus>>,
    pub(crate) clipboard: Option<Box<dyn Clipboard>>,
}
