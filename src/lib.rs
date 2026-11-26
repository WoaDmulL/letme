//! Let me type, paste, move, focus and control.
//!
//! `letme` presses keys, types text, moves and clicks the pointer, activates windows, and reads
//! and writes the clipboard. It is planned for Windows, macOS, X11 and Wayland, and has no
//! dependencies: this crate implements every protocol it uses.
//!
//! Only X11 works so far; elsewhere every function returns [`Error::Unsupported`]. Use
//! [`LetMe::can`] to ask what the current desktop offers.
//!
//! ```no_run
//! use letme::{LetMe, Window};
//!
//! LetMe::focus(Window::class("firefox"))?;
//! LetMe::press("ctrl+l")?;
//! LetMe::type_text("example.org\n")?;
//! # Ok::<(), letme::Error>(())
//! ```

mod api;
mod backend;
mod proto;

pub use api::{
    Button, Capability, Combo, Content, Error, FunctionKey, IntoCombo, Key, LetMe, Modifier, Named,
    PNG_MIME, ProtocolError, Result, Session, TEXT_MIME, Window,
};
