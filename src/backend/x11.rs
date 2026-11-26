//! The X11 backend: XTEST for keys and the pointer, EWMH for focus, selections for the clipboard.
//! It needs no unsafe code: the protocol runs over a Unix socket. Values come from the server,
//! so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

mod clipboard;
mod connection;
mod focus;
mod keyboard;
mod pointer;

#[cfg(test)]
mod fake_server;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{Backends, Clipboard, Focus, Keyboard, Pointer};
use crate::Result;
use connection::Connection;
pub(crate) use connection::Settings;

/// The capabilities share one connection; the clipboard owner opens its own.
type Shared = Arc<Mutex<Connection>>;

/// Each capability the server offers. Without XTEST there is no keyboard or pointer; without an
/// EWMH window manager there is no focus.
pub(crate) fn connect(settings: &Settings) -> Result<Backends> {
    let mut connection = Connection::open(settings)?;
    let xtest = connection.extension("XTEST")?;
    let xkb = keyboard::enable_xkb(&mut connection)?;
    let ewmh = focus::supported(&mut connection)?;
    let shared = Arc::new(Mutex::new(connection));

    let keyboard = xtest.map(|opcode| {
        let keyboard = keyboard::X11Keyboard::new(Arc::clone(&shared), opcode, xkb);
        Box::new(keyboard) as Box<dyn Keyboard>
    });
    let pointer = xtest.map(|opcode| {
        Box::new(pointer::X11Pointer::new(Arc::clone(&shared), opcode)) as Box<dyn Pointer>
    });
    let focus = ewmh.then(|| Box::new(focus::X11Focus::new(Arc::clone(&shared))) as Box<dyn Focus>);
    let clipboard = clipboard::X11Clipboard::new(shared, settings.clone());
    Ok(Backends {
        keyboard,
        pointer,
        focus,
        clipboard: Some(Box::new(clipboard) as Box<dyn Clipboard>),
    })
}

fn lock(shared: &Shared) -> MutexGuard<'_, Connection> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}
