//! The macOS backend: CoreGraphics events for keys and the pointer; `NSRunningApplication`, the
//! window list and Accessibility for focus; the general pasteboard for the clipboard. macOS drops
//! posted events without an error unless the user gave the Accessibility permission, so each
//! capability that needs it checks first; the clipboard does not need it.
#![warn(clippy::arithmetic_side_effects)]

mod clipboard;
mod focus;
mod keyboard;
mod pointer;

use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use super::{Backends, Direction};
use crate::{Error, Permission, ProtocolError, Result};

/// The capabilities share one permission, so a session asks macOS once.
type Shared = Arc<Mutex<Trust>>;

/// `focus_wait` is how long an app may take to come to the front.
pub(crate) fn connect(focus_wait: Duration) -> Backends {
    let permission = Arc::new(Mutex::new(Trust::default()));
    let keyboard = keyboard::MacosKeyboard::new(Arc::clone(&permission));
    let pointer = pointer::MacosPointer::new(Arc::clone(&permission));
    let focus = focus::MacosFocus::new(permission, focus_wait);
    Backends {
        keyboard: Some(Box::new(keyboard)),
        pointer: Some(Box::new(pointer)),
        focus: Some(Box::new(focus)),
        clipboard: Some(Box::new(clipboard::MacosClipboard)),
    }
}

/// The Accessibility permission check. The first check asks macOS to show the dialog that leads
/// the user to the setting; later checks only read the permission.
#[derive(Default)]
struct Trust {
    asked: bool,
}

impl Trust {
    fn require(&mut self) -> Result<()> {
        let trusted = if self.asked {
            letme_sys::is_trusted()
        } else {
            self.asked = true;
            letme_sys::ask_for_trust()
        };
        if trusted {
            Ok(())
        } else {
            Err(Error::NotPermitted(Permission::Accessibility))
        }
    }
}

fn require(permission: &Shared) -> Result<()> {
    permission
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .require()
}

fn direction(direction: Direction) -> letme_sys::Direction {
    match direction {
        Direction::Press => letme_sys::Direction::Press,
        Direction::Release => letme_sys::Direction::Release,
    }
}

fn refused(error: io::Error) -> Error {
    Error::Protocol(ProtocolError::caused_by("macOS refused a request", error))
}
