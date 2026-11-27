//! Let me type, paste, move, focus and control.
//!
//! `letme` presses keys, types text, moves and clicks the pointer, activates windows, and reads
//! and writes the clipboard. It is planned for Windows, macOS, X11 and Wayland, and has no
//! third-party dependencies: this crate implements every protocol it uses, and the system calls
//! `std` lacks live in `letme-sys`, the other crate in its repository.
//!
//! X11 and the wlroots Wayland compositors work so far, and macOS is written but not yet tried on
//! a Mac; elsewhere every function returns [`Error::Unsupported`]. Use [`LetMe::can`] to ask what
//! the current desktop offers.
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
    Button, Capability, Combo, Content, Error, FunctionKey, IntoCombo, Key, LetMe, Modifier, Named,
    PNG_MIME, Permission, ProtocolError, Result, Session, TEXT_MIME, Window,
};
