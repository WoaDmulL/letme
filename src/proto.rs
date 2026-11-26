//! Pure codecs: bytes in, values out, and back. No I/O, so every function is tested on bytes.
//! Lengths come from another process, so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

mod bytes;
pub(crate) mod x11;

pub(crate) use bytes::{Reader, Writer};
