mod capability;
#[cfg(target_os = "linux")]
mod deferred;
#[cfg(target_os = "linux")]
mod ei;
#[cfg(test)]
pub(crate) mod fake;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "linux")]
mod paste_wait;
#[cfg(target_os = "linux")]
mod pipe;
#[cfg(target_os = "linux")]
mod portal;
mod select;
#[cfg(all(unix, not(target_os = "macos")))]
mod stream;
#[cfg(all(unix, not(target_os = "macos")))]
mod sync;
pub(crate) mod timing;
#[cfg(target_os = "linux")]
mod uinput;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
mod x11;

pub(crate) use capability::{Backends, Clipboard, Direction, Focus, Keeper, Keyboard, Pointer};
pub(crate) use select::{connect, options_from_env, paste_combo};
