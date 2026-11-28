use std::time::Duration;

use super::connection::{Event, unreadable};
use super::{Connection, Shared, lock};
use crate::api::{WindowMatch, same_class};
use crate::backend::{Focus, timing};
use crate::proto::wayland::interface;
use crate::proto::wayland::toplevel::{self, ManagerEvent};
use crate::{Capability, Error, Operation, Result, Window};

/// Focus through `zwlr_foreign_toplevel_manager_v1`. Each call binds the manager, reads every
/// window, and stops it again, so the windows are never out of date.
pub(crate) struct WaylandFocus {
    connection: Shared,
    activation: Activation,
}

/// The seat that asks for the window, and how long the compositor may take.
#[derive(Clone, Copy)]
struct Activation {
    seat: u32,
    wait: Duration,
}

impl WaylandFocus {
    pub(crate) fn new(connection: Shared, seat: u32, wait: Duration) -> Self {
        Self {
            connection,
            activation: Activation { seat, wait },
        }
    }
}

impl Focus for WaylandFocus {
    fn focus(&mut self, window: Window) -> Result<()> {
        if matches!(window.0, WindowMatch::Pid(_)) {
            return Err(Error::UnsupportedOperation(Operation::FocusByPid));
        }
        let mut connection = lock(&self.connection);
        let manager = connection
            .bind(interface::TOPLEVEL_MANAGER)?
            .ok_or(Error::Unsupported(Capability::Focus))?;
        let mut toplevels = Toplevels::default();
        let activation = self.activation;
        let activated = activate_match(
            &mut connection,
            &mut toplevels,
            manager,
            &window,
            activation,
        );
        let released = release(&mut connection, &toplevels, manager);
        activated.and(released)
    }
}

/// The windows the manager announced, by handle, in the order it announced them.
#[derive(Debug, Default)]
struct Toplevels {
    windows: Vec<(u32, Toplevel)>,
}

#[derive(Debug, Default)]
struct Toplevel {
    title: String,
    app_id: String,
    activated: bool,
    closed: bool,
}

fn activate_match(
    connection: &mut Connection,
    toplevels: &mut Toplevels,
    manager: u32,
    window: &Window,
    activation: Activation,
) -> Result<()> {
    for event in connection.roundtrip()? {
        toplevels.read(manager, &event)?;
    }
    let Some(handle) = toplevels.first(&window.0) else {
        return Err(Error::NoWindow(window.clone()));
    };
    if activate(connection, toplevels, manager, handle, activation)? {
        Ok(())
    } else {
        Err(Error::NotActivated(window.clone()))
    }
}

/// Asks the compositor to activate the window, then waits until it says it did: a `type` right
/// after `focus` must reach the new window. `false` when it never does or the window closes.
fn activate(
    connection: &mut Connection,
    toplevels: &mut Toplevels,
    manager: u32,
    handle: u32,
    activation: Activation,
) -> Result<bool> {
    connection.send(toplevel::activate(handle, activation.seat))?;
    let deadline = timing::deadline(activation.wait);
    loop {
        match toplevels.window(handle) {
            Some(window) if window.activated => return Ok(true),
            Some(window) if !window.closed => {}
            _ => return Ok(false),
        }
        let Some(event) = connection.next_event(Some(deadline))? else {
            return Ok(false);
        };
        toplevels.read(manager, &event)?;
    }
}

/// Destroys every handle and stops the manager. The compositor can announce windows until it
/// takes the stop, and their handles need destroying too.
fn release(connection: &mut Connection, toplevels: &Toplevels, manager: u32) -> Result<()> {
    for &(handle, _) in &toplevels.windows {
        connection.send(toplevel::destroy(handle))?;
    }
    connection.send(toplevel::stop(manager))?;
    for event in connection.roundtrip()? {
        if event.object != manager {
            continue;
        }
        if let ManagerEvent::Toplevel(handle) =
            toplevel::manager_event(&event.bytes).ok_or_else(unreadable)?
        {
            connection.send(toplevel::destroy(handle))?;
        }
    }
    Ok(())
}

impl Toplevels {
    fn read(&mut self, manager: u32, event: &Event) -> Result<()> {
        if event.object == manager {
            let announced = toplevel::manager_event(&event.bytes).ok_or_else(unreadable)?;
            if let ManagerEvent::Toplevel(handle) = announced {
                self.windows.push((handle, Toplevel::default()));
            }
            return Ok(());
        }
        let Some((_, window)) = self
            .windows
            .iter_mut()
            .find(|(handle, _)| *handle == event.object)
        else {
            return Ok(());
        };
        match toplevel::event(&event.bytes).ok_or_else(unreadable)? {
            toplevel::Event::Title(title) => window.title = title,
            toplevel::Event::AppId(app_id) => window.app_id = app_id,
            toplevel::Event::Activated(activated) => window.activated = activated,
            toplevel::Event::Closed => window.closed = true,
            toplevel::Event::Other => {}
        }
        Ok(())
    }

    /// The first open window that matches, in the compositor's order: wlroots lists the newest
    /// first.
    fn first(&self, wanted: &WindowMatch) -> Option<u32> {
        let found = self.windows.iter().find(|(_, window)| {
            !window.closed
                && match wanted {
                    WindowMatch::Title(text) => window.title.contains(text.as_str()),
                    WindowMatch::Class(class) => same_class(class, &window.app_id),
                    WindowMatch::Pid(_) => false,
                }
        });
        found.map(|&(handle, _)| handle)
    }

    fn window(&self, handle: u32) -> Option<&Toplevel> {
        self.windows
            .iter()
            .find(|(known, _)| *known == handle)
            .map(|(_, window)| window)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, Log, Request, event, message, uints};
    use super::*;

    const REGISTRY: u32 = 2;
    const SEAT: u32 = 30;
    const FIRST: u32 = 0xff00_0001;
    const SECOND: u32 = 0xff00_0002;
    const LATE: u32 = 0xff00_0003;

    fn announce(manager: u32, handle: u32, title: &str, app_id: &str) -> Vec<Vec<u8>> {
        vec![
            message(manager, 0, |args| {
                args.object(handle);
            }),
            message(handle, 0, |args| {
                args.string(title);
            }),
            message(handle, 1, |args| {
                args.string(app_id);
            }),
            message(handle, 5, |_| {}),
        ]
    }

    fn activated(handle: u32) -> Vec<u8> {
        message(handle, 4, |args| {
            args.array(&2_u32.to_ne_bytes());
        })
    }

    /// A compositor with two windows. It activates a window when asked if `obeys`, and
    /// announces one more window when it takes the stop.
    fn compositor(obeys: bool) -> impl FnMut(&Request, &Log) -> Vec<Vec<u8>> {
        let mut manager = None;
        move |request, _| {
            let mut events = fake_server::globals(request, &[(1, interface::TOPLEVEL_MANAGER)]);
            if let Some((_, id)) = fake_server::bound(request, REGISTRY) {
                manager = Some(id);
                events.extend(announce(id, FIRST, "First window", "first"));
                events.extend(announce(id, SECOND, "Second window", "second"));
            }
            if request.opcode == 4 && obeys {
                events.push(activated(request.object));
            }
            if Some(request.object) == manager && request.opcode == 0 {
                events.extend(announce(request.object, LATE, "Late", "late"));
                events.push(uints(request.object, 1, &[]));
            }
            events
        }
    }

    fn focus(obeys: bool) -> (WaylandFocus, Log) {
        let (mut connection, log) = fake_server::serve_with(compositor(obeys));
        connection.read_registry().unwrap();
        (
            WaylandFocus::new(Arc::new(Mutex::new(connection)), SEAT, timing::FOCUS_WAIT),
            log,
        )
    }

    /// The handles destroyed, once the server has every request `focus` sent.
    fn destroyed(focus: &WaylandFocus, log: &Log) -> Vec<u32> {
        lock(&focus.connection).roundtrip().unwrap();
        let requests = log.requests();
        let destroys = requests.iter().filter(|request| request.opcode == 7);
        destroys.map(|request| request.object).collect()
    }

    #[test]
    fn the_window_that_matches_is_activated_and_every_handle_destroyed() {
        let (mut focus, log) = focus(true);
        focus.focus(Window::class("second")).unwrap();
        let requests = log.requests();
        let activate = requests.iter().find(|request| request.opcode == 4).unwrap();
        assert_eq!((activate.object, activate.word(0)), (SECOND, SEAT));
        assert_eq!(destroyed(&focus, &log), [FIRST, SECOND, LATE]);
    }

    #[test]
    fn a_class_matches_the_app_id_in_any_case_and_a_title_only_in_its_own() {
        let (mut focus, log) = focus(true);
        focus.focus(Window::class("SECOND")).unwrap();
        let requests = log.requests();
        let activate = requests.iter().find(|request| request.opcode == 4).unwrap();
        assert_eq!(activate.object, SECOND);
        let result = focus.focus(Window::title("second window"));
        assert!(matches!(result, Err(Error::NoWindow(_))), "{result:?}");
    }

    #[test]
    fn no_window_that_matches_is_reported() {
        let (mut focus, log) = focus(true);
        let result = focus.focus(Window::title("Third"));
        assert!(matches!(result, Err(Error::NoWindow(_))), "{result:?}");
        assert_eq!(destroyed(&focus, &log), [FIRST, SECOND, LATE]);
    }

    #[test]
    fn a_window_the_compositor_does_not_activate_is_reported() {
        let (mut focus, _log) = focus(false);
        let result = focus.focus(Window::title("First"));
        assert!(matches!(result, Err(Error::NotActivated(_))), "{result:?}");
    }

    #[test]
    fn focus_by_pid_is_an_operation_wlroots_lacks_and_binds_nothing() {
        let (mut focus, log) = focus(true);
        let result = focus.focus(Window::pid(1));
        assert!(
            matches!(
                result,
                Err(Error::UnsupportedOperation(Operation::FocusByPid))
            ),
            "{result:?}"
        );
        let binds = log.requests();
        assert!(
            binds
                .iter()
                .all(|request| fake_server::bound(request, REGISTRY).is_none())
        );
    }

    #[test]
    fn the_first_open_window_listed_that_matches_wins() {
        const MANAGER: u32 = 6;
        let mut toplevels = Toplevels::default();
        for (handle, title, app_id) in [
            (3, "Alpha again", "first"),
            (2, "Beta window", "second"),
            (1, "Alpha window", "first"),
        ] {
            for bytes in announce(MANAGER, handle, title, app_id) {
                let object = u32::from_ne_bytes(bytes[..4].try_into().unwrap());
                toplevels.read(MANAGER, &Event { object, bytes }).unwrap();
            }
        }
        let title = WindowMatch::Title("Alpha".to_owned());
        assert_eq!(toplevels.first(&title), Some(3));
        assert_eq!(toplevels.first(&WindowMatch::Class("sec".to_owned())), None);
        toplevels.read(MANAGER, &event(3, 6, |_| {})).unwrap();
        assert_eq!(toplevels.first(&title), Some(1));
    }
}
