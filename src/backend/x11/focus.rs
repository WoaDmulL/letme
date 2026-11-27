use std::thread;
use std::time::Instant;

use super::{Connection, Shared, lock};
use crate::api::WindowMatch;
use crate::backend::{Focus, timing};
use crate::proto::x11::{self as proto, event_mask};
use crate::{Error, Result, Window};

/// The source of a `_NET_ACTIVE_WINDOW` request. Window managers apply focus stealing
/// prevention to apps (1), not to pagers and tools (2).
const FROM_A_PAGER: u32 = 2;

/// EWMH: the window manager lists the windows and activates the one asked for.
pub(crate) struct X11Focus {
    connection: Shared,
}

impl X11Focus {
    pub(crate) fn new(connection: Shared) -> Self {
        Self { connection }
    }
}

/// Whether the window manager lists its windows and activates one on request.
pub(crate) fn supported(connection: &mut Connection) -> Result<bool> {
    let supported = connection.atom("_NET_SUPPORTED")?;
    let root = connection.root();
    let atoms = connection.property(root, supported, false)?.words();
    let client_list = connection.atom("_NET_CLIENT_LIST")?;
    let active = connection.atom("_NET_ACTIVE_WINDOW")?;
    Ok(atoms.contains(&client_list) && atoms.contains(&active))
}

impl Focus for X11Focus {
    fn focus(&mut self, window: Window) -> Result<()> {
        let mut connection = lock(&self.connection);
        let Some(target) = find(&mut connection, &window.0)? else {
            return Err(Error::NoWindow(window));
        };
        let active = connection.atom("_NET_ACTIVE_WINDOW")?;
        let message = proto::client_message(target, active, [FROM_A_PAGER, 0, 0, 0, 0]);
        let mask = event_mask::SUBSTRUCTURE_REDIRECT | event_mask::SUBSTRUCTURE_NOTIFY;
        let root = connection.root();
        connection.send(proto::send_event(root, mask, &message))?;
        if wait_until_active(&mut connection, target)? {
            Ok(())
        } else {
            Err(Error::NotActivated(window))
        }
    }
}

/// The newest window that matches: `_NET_CLIENT_LIST` lists windows from oldest to newest. A
/// window can close after the list was read; it matches nothing.
fn find(connection: &mut Connection, wanted: &WindowMatch) -> Result<Option<u32>> {
    let list = connection.atom("_NET_CLIENT_LIST")?;
    let root = connection.root();
    let windows = connection.property(root, list, false)?.words();
    for &window in windows.iter().rev() {
        if matches(connection, window, wanted)? {
            return Ok(Some(window));
        }
    }
    Ok(None)
}

fn matches(connection: &mut Connection, window: u32, wanted: &WindowMatch) -> Result<bool> {
    Ok(match wanted {
        WindowMatch::Title(text) => {
            title(connection, window)?.is_some_and(|title| title.contains(text.as_str()))
        }
        WindowMatch::Class(class) => {
            let value = connection.window_property(window, proto::WM_CLASS)?;
            value.is_some_and(|value| {
                value
                    .value
                    .split(|&byte| byte == 0)
                    .any(|part| part == class.as_bytes())
            })
        }
        WindowMatch::Pid(pid) => {
            let atom = connection.atom("_NET_WM_PID")?;
            let value = connection.window_property(window, atom)?;
            value.is_some_and(|value| value.words().first() == Some(pid))
        }
    })
}

/// `None` when the window closed.
fn title(connection: &mut Connection, window: u32) -> Result<Option<String>> {
    let name = connection.atom("_NET_WM_NAME")?;
    let Some(mut value) = connection
        .window_property(window, name)?
        .map(|name| name.value)
    else {
        return Ok(None);
    };
    if value.is_empty() {
        let Some(old) = connection.window_property(window, proto::WM_NAME)? else {
            return Ok(None);
        };
        value = old.value;
    }
    Ok(Some(String::from_utf8_lossy(&value).into_owned()))
}

/// The window manager activates the window on its own time. Waiting for it here means a
/// `type` right after `focus` reaches the new window. `false` when it never does.
fn wait_until_active(connection: &mut Connection, target: u32) -> Result<bool> {
    let active = connection.atom("_NET_ACTIVE_WINDOW")?;
    let root = connection.root();
    let deadline = timing::deadline(timing::FOCUS_WAIT);
    loop {
        if connection.property(root, active, false)?.words().first() == Some(&target) {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        thread::sleep(timing::FOCUS_POLL);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, Atoms, BAD_WINDOW, ROOT, Request};
    use super::*;

    const GET_PROPERTY: u8 = 20;
    const STRING: u32 = 31;
    const WINDOW: u32 = 33;
    const FIRST: u32 = 0x111;
    const CLOSED: u32 = 0x222;

    /// Lists `FIRST`, then `CLOSED`, which closed after it was listed. `active` is the window
    /// the window manager makes active.
    fn desktop(active: u32) -> impl FnMut(&Request, &mut Atoms) -> Vec<u8> + Send + 'static {
        move |request, atoms| {
            if request.opcode != GET_PROPERTY {
                return Vec::new();
            }
            let sequence = request.sequence;
            let (window, property) = (request.word(0), request.word(1));
            if window == ROOT && property == atoms.get("_NET_CLIENT_LIST") {
                fake_server::property(sequence, WINDOW, 32, &fake_server::words(&[FIRST, CLOSED]))
            } else if window == ROOT {
                fake_server::property(sequence, WINDOW, 32, &fake_server::words(&[active]))
            } else if window == CLOSED {
                fake_server::error(sequence, BAD_WINDOW, CLOSED, GET_PROPERTY)
            } else {
                fake_server::property(sequence, STRING, 8, b"first\0First\0")
            }
        }
    }

    fn focus_on(active: u32) -> X11Focus {
        X11Focus::new(Arc::new(Mutex::new(fake_server::serve(desktop(active)))))
    }

    #[test]
    fn a_listed_window_that_closed_does_not_stop_the_search() {
        focus_on(FIRST).focus(Window::class("first")).unwrap();
    }

    #[test]
    fn a_window_the_window_manager_does_not_activate_is_reported() {
        let result = focus_on(ROOT).focus(Window::class("first"));
        assert!(matches!(result, Err(Error::NotActivated(_))), "{result:?}");
    }
}
