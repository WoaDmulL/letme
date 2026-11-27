use std::thread;
use std::time::Instant;

use letme_sys::AppWindow;

use super::{Shared, refused, require};
use crate::api::WindowMatch;
use crate::backend::{Focus, timing};
use crate::{Error, Result, Window};

/// `NSRunningApplication` finds an app by bundle id; the window list and Accessibility find a
/// window by title. Accessibility raises the window, and the app is brought to the front.
pub(crate) struct MacosFocus {
    permission: Shared,
}

impl MacosFocus {
    pub(crate) fn new(permission: Shared) -> Self {
        Self { permission }
    }
}

impl Focus for MacosFocus {
    fn focus(&mut self, window: Window) -> Result<()> {
        require(&self.permission)?;
        let Some(target) = find(&window.0)? else {
            return Err(Error::NoWindow(window));
        };
        if !letme_sys::activate(target.pid).map_err(refused)? {
            return Err(Error::NoWindow(window));
        }
        if wait_until_focused(&target) {
            Ok(())
        } else {
            Err(Error::NotActivated(window))
        }
    }
}

/// The app of `pid` and, for a title, the window in it that must get the focus.
struct Target {
    pid: i32,
    window: Option<AppWindow>,
}

/// For a title, the matching window is raised too.
fn find(wanted: &WindowMatch) -> Result<Option<Target>> {
    match wanted {
        WindowMatch::Pid(pid) => Ok(i32::try_from(*pid).ok().map(app)),
        WindowMatch::Class(class) => regular_app(class),
        WindowMatch::Title(text) => raise_titled(text),
    }
}

fn app(pid: i32) -> Target {
    Target { pid, window: None }
}

fn regular_app(class: &str) -> Result<Option<Target>> {
    let apps = letme_sys::running_apps(class).map_err(refused)?;
    let regular = apps.into_iter().find(|running| running.regular);
    Ok(regular.map(|running| app(running.pid)))
}

fn raise_titled(text: &str) -> Result<Option<Target>> {
    for pid in letme_sys::window_owners().map_err(refused)? {
        let window = letme_sys::raise_window(pid, |title| title.contains(text)).map_err(refused)?;
        if window.is_some() {
            return Ok(Some(Target { pid, window }));
        }
    }
    Ok(None)
}

/// Waiting here means a `type` right after `focus` reaches the new window.
fn wait_until_focused(target: &Target) -> bool {
    let deadline = timing::deadline(timing::FOCUS_WAIT);
    loop {
        if is_focused(target) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(timing::FOCUS_POLL);
    }
}

fn is_focused(target: &Target) -> bool {
    letme_sys::focused_app() == Some(target.pid)
        && target.window.as_ref().is_none_or(AppWindow::is_focused)
}
