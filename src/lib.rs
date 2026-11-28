//! `letme` presses keys, types text, moves and clicks the pointer, activates windows, and reads
//! and writes the clipboard on Windows, macOS, X11 and Wayland. It has no third-party
//! dependencies: this crate implements every protocol it uses, and the system calls `std` lacks
//! live in `letme-sys`, the other crate in its repository.
//!
//! What works depends on the desktop: [`LetMe::can`] says which capabilities the current desktop
//! offers, and a missing one returns [`Error::Unsupported`].
//!
//! ```no_run
//! use letme::{LetMe, Window};
//!
//! LetMe::focus(Window::class("firefox"))?;
//! LetMe::press("ctrl+l")?;
//! LetMe::type_text("example.org\n")?;
//! # Ok::<(), letme::Error>(())
//! ```

#![forbid(unsafe_code)]

mod api;
mod backend;
#[cfg(all(unix, not(target_os = "macos")))]
mod proto;

pub use api::{
    Blocked, Button, Capability, Combo, Content, Error, FunctionKey, Insert, IntoCombo, Key, LetMe,
    Modifier, Named, Operation, Options, PNG_MIME, Permission, Persist, ProtocolError, Result,
    Session, TEXT_MIME, Window,
};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
