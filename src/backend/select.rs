use std::env;
#[cfg(all(unix, not(target_os = "macos")))]
use std::path::{Path, PathBuf};

use super::Backends;
use crate::{Combo, Modifier, Result};

/// `LETME_BACKEND=none` connects to no backend, so tests can run `letme` on a real desktop
/// without typing into it.
const BACKEND_VARIABLE: &str = "LETME_BACKEND";

pub(crate) fn connect() -> Result<Backends> {
    if env::var_os(BACKEND_VARIABLE).is_some_and(|name| name == "none") {
        return Ok(Backends::default());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(settings) = x11_settings() {
        return super::x11::connect(&settings);
    }
    Ok(Backends::default())
}

/// X11 only in an X11 session. A Wayland session's `DISPLAY` is `XWayland`, which reaches only the
/// X11 apps: typing there would miss every Wayland window without an error.
#[cfg(all(unix, not(target_os = "macos")))]
fn x11_settings() -> Option<super::x11::Settings> {
    if env::var_os("WAYLAND_DISPLAY").is_some() {
        return None;
    }
    let display = env::var("DISPLAY")
        .ok()
        .filter(|display| !display.is_empty())?;
    let authority = env::var_os("XAUTHORITY")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(".Xauthority")));
    Some(super::x11::Settings {
        display,
        authority,
        hostname: hostname(),
    })
}

/// `~/.Xauthority` names the host each cookie is for.
#[cfg(all(unix, not(target_os = "macos")))]
fn hostname() -> Vec<u8> {
    let read = |path| std::fs::read(path).ok();
    let mut name = read("/proc/sys/kernel/hostname")
        .or_else(|| read("/etc/hostname"))
        .unwrap_or_default();
    name.truncate(name.trim_ascii_end().len());
    name
}

pub(crate) fn paste_combo() -> Combo {
    let modifier = if cfg!(target_os = "macos") {
        Modifier::Super
    } else {
        Modifier::Control
    };
    Combo::shortcut(modifier, 'v')
}
