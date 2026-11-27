use std::env;
#[cfg(all(unix, not(target_os = "macos")))]
use std::ffi::{OsStr, OsString};
#[cfg(target_os = "linux")]
use std::io;
#[cfg(all(unix, not(target_os = "macos")))]
use std::path::{Path, PathBuf};

use super::Backends;
#[cfg(target_os = "linux")]
use crate::Error;
use crate::{Combo, Modifier, Result};

/// `LETME_BACKEND=none` connects to no backend, so tests can run `letme` on a real desktop
/// without typing into it.
const BACKEND_VARIABLE: &str = "LETME_BACKEND";

pub(crate) fn connect() -> Result<Backends> {
    if env::var_os(BACKEND_VARIABLE).is_some_and(|name| name == "none") {
        return Ok(Backends::default());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    let wayland = wayland_display(env::var_os("WAYLAND_DISPLAY"));
    #[cfg(target_os = "linux")]
    if let Some(display) = &wayland {
        let socket = wayland_socket(PathBuf::from(display), env::var_os("XDG_RUNTIME_DIR"))?;
        return super::wayland::connect(&socket);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(settings) = x11_settings(wayland.as_deref(), env::var("DISPLAY").ok()) {
        return super::x11::connect(&settings);
    }
    #[cfg(target_os = "macos")]
    let platform = Ok(super::macos::connect());
    #[cfg(not(target_os = "macos"))]
    let platform = Ok(Backends::default());
    platform
}

pub(crate) fn paste_combo() -> Combo {
    let modifier = if cfg!(target_os = "macos") {
        Modifier::Super
    } else {
        Modifier::Control
    };
    Combo::shortcut(modifier, 'v')
}

/// An empty `WAYLAND_DISPLAY` is unset: `WAYLAND_DISPLAY= letme …` asks for X11.
#[cfg(all(unix, not(target_os = "macos")))]
fn wayland_display(value: Option<OsString>) -> Option<OsString> {
    value.filter(|display| !display.is_empty())
}

/// `WAYLAND_DISPLAY` names a socket in `XDG_RUNTIME_DIR`, or is the socket's path itself.
#[cfg(target_os = "linux")]
fn wayland_socket(display: PathBuf, runtime_dir: Option<OsString>) -> Result<PathBuf> {
    if display.is_absolute() {
        return Ok(display);
    }
    let runtime_dir = runtime_dir.filter(|dir| !dir.is_empty()).ok_or_else(|| {
        let message = "WAYLAND_DISPLAY names a socket, but XDG_RUNTIME_DIR is not set";
        Error::Connect(io::Error::new(io::ErrorKind::NotFound, message))
    })?;
    Ok(Path::new(&runtime_dir).join(display))
}

/// X11 only in an X11 session. A Wayland session's `DISPLAY` is `XWayland`, which reaches only the
/// X11 apps: typing there would miss every Wayland window without an error.
#[cfg(all(unix, not(target_os = "macos")))]
fn x11_settings(wayland: Option<&OsStr>, display: Option<String>) -> Option<super::x11::Settings> {
    if wayland.is_some() {
        return None;
    }
    let display = display.filter(|display| !display.is_empty())?;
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

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn an_empty_wayland_display_leaves_the_session_to_x11() {
        let display = Some(":1".to_owned());
        let empty = wayland_display(Some(OsString::new()));
        assert!(x11_settings(empty.as_deref(), display.clone()).is_some());
        let named = wayland_display(Some("wayland-1".into()));
        assert!(x11_settings(named.as_deref(), display).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wayland_display_name_is_a_socket_in_the_runtime_dir() {
        let socket = wayland_socket("wayland-1".into(), Some("/run/user/1000".into())).unwrap();
        assert_eq!(socket, Path::new("/run/user/1000/wayland-1"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wayland_display_path_is_the_socket() {
        let socket = wayland_socket("/tmp/sway/wayland-1".into(), None).unwrap();
        assert_eq!(socket, Path::new("/tmp/sway/wayland-1"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wayland_display_name_without_a_runtime_dir_cannot_connect() {
        let error = wayland_socket("wayland-1".into(), None).unwrap_err();
        assert!(matches!(error, Error::Connect(_)));
    }
}
