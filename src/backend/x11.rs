//! The X11 backend: XTEST for keys and the pointer, EWMH for focus, selections for the clipboard.
//! Values come from the server, so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

mod clipboard;
mod connection;
mod focus;
mod keyboard;
mod pointer;
mod terminal;

#[cfg(test)]
mod fake_server;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::sync::lock;
use super::{Backends, Clipboard, Focus, Keyboard, Pointer};
use crate::{Combo, Result};
use connection::Connection;
pub(crate) use connection::Settings;

/// The capabilities share one connection; the clipboard owner opens its own.
type Shared = Arc<Mutex<Connection>>;

/// Each capability the server offers. Without XTEST there is no keyboard or pointer; without an
/// EWMH window manager there is no focus. `paste_keys` are the caller's paste combos by
/// `WM_CLASS` name.
pub(crate) fn connect(
    settings: &Settings,
    focus_wait: Duration,
    paste_keys: &[(String, Combo)],
) -> Result<Backends> {
    let mut connection = Connection::open(settings)?;
    let xtest = connection.extension("XTEST")?;
    let xkb = keyboard::enable_xkb(&mut connection)?;
    let ewmh = focus::supported(&mut connection)?;
    let shared = Arc::new(Mutex::new(connection));

    let keyboard = xtest.map(|opcode| {
        let paste_keys = paste_keys.to_vec();
        let keyboard = keyboard::X11Keyboard::new(Arc::clone(&shared), opcode, xkb, paste_keys);
        Box::new(keyboard) as Box<dyn Keyboard>
    });
    let pointer = xtest.map(|opcode| {
        Box::new(pointer::X11Pointer::new(Arc::clone(&shared), opcode)) as Box<dyn Pointer>
    });
    let focus = ewmh
        .then(|| Box::new(focus::X11Focus::new(Arc::clone(&shared), focus_wait)) as Box<dyn Focus>);
    let clipboard = clipboard::X11Clipboard::new(shared, settings.clone());
    Ok(Backends {
        keyboard,
        pointer,
        focus,
        clipboard: Some(Box::new(clipboard) as Box<dyn Clipboard>),
    })
}
