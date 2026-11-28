use std::thread;
use std::time::{Duration, Instant};

use letme_sys::{AppWindow, RunningApp};

use super::{Shared, refused, require};
use crate::api::{WindowMatch, same_class};
use crate::backend::{Focus, timing};
use crate::{Error, Result, Window};

/// The running apps give an app by bundle id; the window list and Accessibility find a window by
/// title. Accessibility raises the window, and the app is brought to the front.
pub(crate) struct MacosFocus {
    permission: Shared,
    wait: Duration,
}

impl MacosFocus {
    /// `wait` is how long the app may take to come to the front.
    pub(crate) fn new(permission: Shared, wait: Duration) -> Self {
        Self { permission, wait }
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
        if wait_until_focused(&target, self.wait) {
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

/// Apple does not say whether `runningApplicationsWithBundleIdentifier:` ignores case, so a
/// class it does not find is compared with the apps that own a window. `runningApplications`
/// would list every app, but it changes only while the main run loop runs, and `letme` runs none.
fn regular_app(class: &str) -> Result<Option<Target>> {
    let named = letme_sys::running_apps(class).map_err(refused)?;
    if let Some(pid) = first_regular(&named, class) {
        return Ok(Some(app(pid)));
    }
    let mut owners = Vec::new();
    for pid in letme_sys::window_owners().map_err(refused)? {
        owners.extend(letme_sys::running_app(pid).map_err(refused)?);
    }
    Ok(first_regular(&owners, class).map(app))
}

fn first_regular(apps: &[RunningApp], class: &str) -> Option<i32> {
    let found = apps.iter().find(|running| {
        running.regular
            && running
                .bundle_id
                .as_deref()
                .is_some_and(|bundle_id| same_class(class, bundle_id))
    });
    found.map(|running| running.pid)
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
fn wait_until_focused(target: &Target, wait: Duration) -> bool {
    let deadline = timing::deadline(wait);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn running(pid: i32, regular: bool, bundle_id: Option<&str>) -> RunningApp {
        RunningApp {
            pid,
            regular,
            bundle_id: bundle_id.map(str::to_owned),
        }
    }

    #[test]
    fn a_class_is_the_bundle_id_of_a_regular_app_in_any_case() {
        let apps = [
            running(1, false, Some("com.apple.Safari")),
            running(2, true, None),
            running(3, true, Some("com.apple.Safari")),
        ];
        assert_eq!(first_regular(&apps, "com.apple.safari"), Some(3));
        assert_eq!(first_regular(&apps, "COM.APPLE.SAFARI"), Some(3));
        assert_eq!(first_regular(&apps, "com.apple"), None);
    }
}
