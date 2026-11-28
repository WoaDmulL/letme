use std::time::Duration;

fn delays() {
    // ruleid: duration-outside-timing
    thread::sleep(Duration::from_millis(30));
    // ruleid: duration-outside-timing
    std::thread::sleep(std::time::Duration::from_secs_f32(0.5));
    // ok: duration-outside-timing
    thread::sleep(timing::CLIPBOARD_SETTLE);
}

// ruleid: duration-outside-timing
const SETTLE: Duration = Duration::from_millis(30);

// ruleid: target-os-outside-selector
#[cfg(target_os = "linux")]
fn linux_only() {}

// ruleid: target-os-outside-selector
#[cfg(any(target_os = "freebsd", target_os = "linux"))]
fn bsd_or_linux() {}

// ruleid: target-os-outside-selector
#[cfg(windows)]
fn windows_only() {}

// ruleid: target-os-outside-selector
#[cfg(unix)]
fn unix_only() {}

// ruleid: target-os-outside-selector
#[cfg_attr(target_os = "macos", path = "macos.rs")]
mod platform;

fn paste_key() -> Modifier {
    // ruleid: target-os-outside-selector
    if cfg!(target_os = "macos") { Modifier::Super } else { Modifier::Control }
}

// ok: target-os-outside-selector
#[cfg(test)]
mod tests {}

fn session() -> bool {
    // ruleid: env-read-outside-selector
    std::env::var("WAYLAND_DISPLAY").is_ok()
}

fn display() -> Option<OsString> {
    // ruleid: env-read-outside-selector
    env::var_os("DISPLAY")
}

fn everything() -> usize {
    // ruleid: env-read-outside-selector
    std::env::vars().count()
}

// ruleid: env-read-outside-selector
const HOME: Option<&str> = option_env!("HOME");

// ruleid: env-read-outside-selector
const BACKEND: &str = env!("LETME_BUILD_BACKEND");

// ok: env-read-outside-selector
const VERSION: &str = env!("CARGO_PKG_VERSION");

// ruleid: env-read-outside-selector
use std::env::var;

// ruleid: env-read-outside-selector
use std::env::{args, var};

// ok: env-read-outside-selector
fn arguments() -> Vec<String> {
    std::env::args().collect()
}

// ruleid: cross-backend-import
use crate::backend::wayland::Connection;

// ruleid: cross-backend-import
use super::super::portal::Session;

// ruleid: cross-backend-import
use super::wayland::Registry;

// ruleid: cross-backend-import
use crate::backend::{timing, x11};

// ruleid: cross-backend-import
use super::super::ei::connect;

// ok: cross-backend-import
use super::super::either::Either;

// ruleid: cross-backend-import
use crate::backend::ei::connect;

// ruleid: cross-backend-import
use crate::backend::{ei, timing};

// ok: cross-backend-import
use crate::proto::wire::Message;

// ok: cross-backend-import
use crate::proto::ei::Interface;

// ok: cross-backend-import
use super::eis::Server;

// ok: cross-backend-import
use super::conn::Connection;

// ok: cross-backend-import
use super::super::{Keyboard, timing};
