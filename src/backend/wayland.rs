//! The Wayland backend for compositors with the wlroots protocols: a virtual keyboard and pointer
//! for input, foreign-toplevel for focus, data-control for the clipboard. Values come from the
//! compositor, so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

mod clipboard;
mod connection;
mod focus;
mod keyboard;
mod pointer;

#[cfg(test)]
mod fake_server;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::sync::lock;
use super::{Backends, Clipboard, Focus, Keyboard, Pointer};
use crate::Result;
use crate::proto::wayland::interface;
use connection::Connection;

/// The capabilities share one connection; the clipboard owner opens its own.
type Shared = Arc<Mutex<Connection>>;

/// Each capability whose globals the compositor offers. `focus_wait` is how long the compositor
/// may take to activate a window.
pub(crate) fn connect(socket: &Path, focus_wait: Duration) -> Result<Backends> {
    let mut connection = Connection::open(socket)?;
    let seat = connection.bind(interface::SEAT)?;
    let keyboard_manager = connection.bind(interface::VIRTUAL_KEYBOARD_MANAGER)?;
    let pointer_manager = connection.bind(interface::VIRTUAL_POINTER_MANAGER)?;
    let xdg_manager = connection.bind(interface::XDG_OUTPUT_MANAGER)?;
    let data_control = match connection.bind(interface::EXT_DATA_CONTROL_MANAGER)? {
        Some(manager) => Some((interface::EXT_DATA_CONTROL_MANAGER, manager)),
        None => connection
            .bind(interface::WLR_DATA_CONTROL_MANAGER)?
            .map(|manager| (interface::WLR_DATA_CONTROL_MANAGER, manager)),
    };
    let toplevels = connection.offers(interface::TOPLEVEL_MANAGER);
    let shared = Arc::new(Mutex::new(connection));

    let keyboard = match (seat, keyboard_manager) {
        (Some(seat), Some(manager)) => {
            let keyboard = keyboard::WaylandKeyboard::new(Arc::clone(&shared), manager, seat)?;
            Some(Box::new(keyboard) as Box<dyn Keyboard>)
        }
        _ => None,
    };
    let pointer = match pointer_manager {
        Some(manager) => {
            let seat = seat.unwrap_or(0);
            let pointer =
                pointer::WaylandPointer::new(Arc::clone(&shared), manager, seat, xdg_manager)?;
            Some(Box::new(pointer) as Box<dyn Pointer>)
        }
        None => None,
    };
    let focus = match seat {
        Some(seat) if toplevels => {
            let focus = focus::WaylandFocus::new(Arc::clone(&shared), seat, focus_wait);
            Some(Box::new(focus) as Box<dyn Focus>)
        }
        _ => None,
    };
    let clipboard = match (seat, data_control) {
        (Some(seat), Some((interface, manager))) => {
            let owner = clipboard::OwnerSettings {
                socket: socket.to_owned(),
                interface,
            };
            let clipboard = clipboard::WaylandClipboard::new(shared, owner, manager, seat);
            Some(Box::new(clipboard) as Box<dyn Clipboard>)
        }
        _ => None,
    };
    Ok(Backends {
        keyboard,
        pointer,
        focus,
        clipboard,
    })
}
