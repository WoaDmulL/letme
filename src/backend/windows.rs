//! The Windows backend: `SendInput` for keys and the pointer, the window list and
//! `SetForegroundWindow` for focus, the clipboard functions for the clipboard. Windows drops input
//! without an error while another desktop has the input, and input to a window of a process with
//! more privileges (UIPI), so keys and buttons check for both first.

mod clipboard;
mod focus;
mod html_format;
mod keyboard;
mod pointer;

use std::io;
use std::time::Duration;

use letme_sys::WindowId;

use super::{Backends, Direction};
use crate::{Blocked, Error, Permission, ProtocolError, Result};

/// `focus_wait` is how long a window may take to come to the foreground.
pub(crate) fn connect(focus_wait: Duration) -> Backends {
    Backends {
        keyboard: Some(Box::new(keyboard::WindowsKeyboard::default())),
        pointer: Some(Box::new(pointer::WindowsPointer)),
        focus: Some(Box::new(focus::WindowsFocus { wait: focus_wait })),
        clipboard: Some(Box::new(clipboard::WindowsClipboard)),
    }
}

/// Fails when input sent now would not arrive: another desktop has it, or `target`, the window
/// that would get it, outranks this process.
fn reachable(target: Option<WindowId>) -> Result<()> {
    if !letme_sys::input_desktop_is_ours() {
        return Err(Error::Blocked(Blocked::InputDesktop));
    }
    if target.is_some_and(letme_sys::uipi_blocks) {
        return Err(Error::NotPermitted(Permission::Elevation));
    }
    Ok(())
}

/// `SendInput` says only that it took none of the input, so the reason is looked for again.
fn not_sent(error: io::Error, target: Option<WindowId>) -> Error {
    match reachable(target) {
        Err(unreachable) => unreachable,
        Ok(()) => Error::Protocol(ProtocolError::caused_by("Windows refused the input", error)),
    }
}

fn direction(direction: Direction) -> letme_sys::Direction {
    match direction {
        Direction::Press => letme_sys::Direction::Press,
        Direction::Release => letme_sys::Direction::Release,
    }
}

fn refused(error: io::Error) -> Error {
    Error::Protocol(ProtocolError::caused_by("Windows refused a request", error))
}
