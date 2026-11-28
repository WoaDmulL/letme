//! The libei backend for GNOME and KDE on Wayland: keys and the pointer as a sender client of
//! the compositor's EIS server, which the `RemoteDesktop` portal or `LIBEI_SOCKET` connects to.
//! Values come from the server, so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

mod connection;
mod devices;
mod keyboard;
mod pointer;

#[cfg(test)]
pub(super) mod fake_server;

use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};

use super::sync::lock;
use super::{Backends, Keyboard, Pointer};
use crate::Result;
use crate::proto::ei::Interface;
use connection::Connection;

type Shared = Arc<Mutex<Connection>>;

/// `name` is what the server may show the user.
pub(crate) fn connect(stream: UnixStream, name: &str) -> Result<Backends> {
    let connection = Connection::open(stream, name)?;
    let offers = |interfaces: &[Interface]| {
        connection
            .devices()
            .iter()
            .any(|device| interfaces.iter().any(|&interface| device.has(interface)))
    };
    let keyboard = offers(&[Interface::Keyboard]);
    let pointer = offers(&devices::POINTER);
    let shared = Arc::new(Mutex::new(connection));
    let keyboard = keyboard
        .then(|| Box::new(keyboard::EiKeyboard::new(Arc::clone(&shared))) as Box<dyn Keyboard>);
    let pointer =
        pointer.then(|| Box::new(pointer::EiPointer::new(Arc::clone(&shared))) as Box<dyn Pointer>);
    Ok(Backends {
        keyboard,
        pointer,
        ..Backends::default()
    })
}

#[cfg(test)]
mod tests {
    use super::fake_server::{
        self, ABSOLUTE_DEVICE, KEYBOARD_DEVICE, POINTER_DEVICE, Reply, SEAT, Setup,
    };
    use super::*;

    #[test]
    fn a_server_with_keyboard_and_pointer_devices_gives_both() {
        let (stream, _log) = fake_server::serve(Setup::default());
        let backends = connect(stream, "letme-test").unwrap();
        assert!(backends.keyboard.is_some() && backends.pointer.is_some());
        assert!(backends.focus.is_none() && backends.clipboard.is_none());
    }

    #[test]
    fn a_server_that_removes_its_devices_gives_neither() {
        let (stream, _log) = fake_server::serve_with(Setup::default(), |request, _| {
            if !request.is(SEAT, 1) {
                return Reply::default();
            }
            let devices = [KEYBOARD_DEVICE, POINTER_DEVICE, ABSOLUTE_DEVICE];
            Reply::of(
                devices
                    .map(|device| fake_server::serial_event(device, 0))
                    .to_vec(),
            )
        });
        let backends = connect(stream, "letme-test").unwrap();
        assert!(backends.keyboard.is_none() && backends.pointer.is_none());
    }
}
