mod capability;
#[cfg(test)]
pub(crate) mod fake;
#[cfg(target_os = "macos")]
mod macos;
mod select;
pub(crate) mod timing;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;

pub(crate) use capability::{Backends, Clipboard, Direction, Focus, Keyboard, Pointer};
pub(crate) use select::{connect, paste_combo};
