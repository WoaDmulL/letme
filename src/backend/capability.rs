//! Each capability has its own trait, because one desktop can need a different backend for each.
//! On KDE, input uses the `RemoteDesktop` portal and the clipboard uses `ext-data-control-v1`.

use std::time::Duration;

use crate::{Button, Combo, Content, Key, Result, Window};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    Press,
    Release,
}

pub(crate) trait Keyboard: Send {
    fn key(&mut self, key: Key, direction: Direction) -> Result<()>;
    /// `text` holds no `\n` or `\t`: [`Session`](crate::Session) presses Enter and Tab itself.
    fn type_text(&mut self, text: &str) -> Result<()>;

    /// Whether the user holds a modifier key that the desktop would add to the keys `letme` sends.
    fn modifiers_held(&mut self) -> Result<bool> {
        Ok(false)
    }

    /// Whether [`Keyboard::type_text`] can type every character of `text`. A backend that types
    /// only what the active layout has says no for the rest, and
    /// [`Session::insert`](crate::Session::insert) pastes the text instead.
    fn can_type(&mut self, text: &str) -> Result<bool> {
        let _ = text;
        Ok(true)
    }

    /// The keys that paste into the focused window, when they are not the platform's own:
    /// terminals paste with Ctrl+Shift+V.
    fn paste_combo(&mut self) -> Result<Option<Combo>> {
        Ok(None)
    }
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

    /// Everything the clipboard holds, one [`Content`] per type, named as this backend names
    /// types, for [`Clipboard::restore`]. Empty when the clipboard is.
    fn save(&mut self) -> Result<Vec<Content>>;

    /// Puts back what [`Clipboard::save`] returned, every type at once. An empty `saved` empties
    /// the clipboard, and `letme` stops serving it.
    fn restore(&mut self, saved: Vec<Content>) -> Result<()>;

    /// Returns once an app has read what [`Clipboard::write`] put there, or after `timeout`.
    /// Where the process itself serves the clipboard (X11, Wayland), a paste must not end before
    /// the target app has asked for the data.
    fn wait_for_reader(&mut self, timeout: Duration) {
        let _ = timeout;
    }

    /// A wait for `letme` to stop serving what it put on the clipboard: another program owns it,
    /// or `letme` emptied it. `None` where the system keeps the clipboard. Each call waits for the
    /// same owner, so a wait that ran out can start again.
    fn keeper(&mut self) -> Option<Keeper> {
        None
    }
}

/// Waits at most the given time, or without a limit for `None`: `true` once `letme` no longer
/// serves the clipboard, `false` when the time ran out first. Runs without the session, so other
/// calls need not wait for it.
pub(crate) type Keeper = Box<dyn FnOnce(Option<Duration>) -> bool + Send>;

#[derive(Default)]
pub(crate) struct Backends {
    pub(crate) keyboard: Option<Box<dyn Keyboard>>,
    pub(crate) pointer: Option<Box<dyn Pointer>>,
    pub(crate) focus: Option<Box<dyn Focus>>,
    pub(crate) clipboard: Option<Box<dyn Clipboard>>,
}
