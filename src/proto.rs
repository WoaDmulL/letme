//! Pure codecs: bytes in, values out, and back. No I/O, so every function is tested on bytes.
//! Lengths come from another process, so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

mod bytes;
pub(crate) mod dbus;
pub(crate) mod ei;
pub(crate) mod evdev;
pub(crate) mod keysym;
pub(crate) mod mime;
pub(crate) mod wayland;
pub(crate) mod wire;
pub(crate) mod x11;
pub(crate) mod xkb;

pub(crate) use bytes::{Reader, Writer};
