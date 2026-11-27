use std::fmt;
use std::io;

use crate::api::WindowMatch;
use crate::{Combo, Key, Window};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The desktop offers no way to provide this capability. Every function that needs the
    /// capability can return it.
    Unsupported(Capability),
    /// The system has not given `letme` a permission it needs. Every function that needs the
    /// permission can return it, until the user gives it.
    NotPermitted(Permission),
    /// The text is not a key combination, or the combination repeats a modifier as its key.
    /// [`LetMe::press`](crate::LetMe::press) and [`Combo::new`](crate::Combo::new) return it.
    InvalidCombo(String),
    /// [`LetMe::focus`](crate::LetMe::focus) found no window that matches.
    NoWindow(Window),
    /// The window manager did not activate the window [`LetMe::focus`](crate::LetMe::focus)
    /// found. Window managers can refuse: qtile does for a hidden scratchpad window.
    NotActivated(Window),
    /// The desktop cannot place the pointer at this position.
    OutOfRange { x: i32, y: i32 },
    /// The keyboard layout lacks the key, and no free keycode is left to put it on.
    NoKeycode(Key),
    /// The desktop is there but would not let `letme` in: no socket, or refused credentials.
    /// The first call of a session returns it.
    Connect(io::Error),
    /// The system would not start the thread that keeps what [`LetMe::copy`](crate::LetMe::copy)
    /// put on the clipboard.
    Thread(io::Error),
    /// The connection to the desktop broke. Any call can return it; the next call through
    /// [`LetMe`](crate::LetMe) connects again.
    Disconnected(io::Error),
    /// The desktop rejected a request, sent something `letme` cannot read, or did not answer.
    Protocol(ProtocolError),
}

/// What went wrong between `letme` and the desktop. The message names the step.
#[derive(Debug)]
pub struct ProtocolError {
    message: String,
    cause: Option<io::Error>,
}

impl ProtocolError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            cause: None,
        }
    }

    /// A step that failed because the system refused a call.
    pub(crate) fn caused_by(message: impl Into<String>, cause: io::Error) -> Self {
        Self {
            cause: Some(cause),
            ..Self::new(message)
        }
    }
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ProtocolError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause
            .as_ref()
            .map(|cause| cause as &(dyn std::error::Error + 'static))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Capability {
    Keyboard,
    Pointer,
    Focus,
    Clipboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Permission {
    /// macOS lets an app post keys and pointer events and raise other apps' windows only with
    /// it. The user gives it in System Settings to the app that runs `letme`, such as the
    /// terminal.
    Accessibility,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(capability) => {
                write!(f, "this desktop offers no way to control the {capability}")
            }
            Self::NotPermitted(permission) => permission.fmt(f),
            Self::InvalidCombo(combo) => write!(f, "not a key combination: {combo:?}"),
            Self::NoWindow(window) => match &window.0 {
                WindowMatch::Title(title) => write!(f, "no window title contains {title:?}"),
                WindowMatch::Class(class) => write!(f, "no window has the class {class:?}"),
                WindowMatch::Pid(pid) => write!(f, "no window belongs to process {pid}"),
            },
            Self::NotActivated(_) => f.write_str("the window manager did not activate the window"),
            Self::OutOfRange { x, y } => {
                write!(f, "the desktop cannot place the pointer at {x}, {y}")
            }
            Self::NoKeycode(key) => write!(
                f,
                "the keyboard layout lacks {} and has no free keycode to put it on",
                Combo::from(*key)
            ),
            Self::Connect(_) => f.write_str("cannot connect to the desktop"),
            Self::Disconnected(_) => f.write_str("lost the connection to the desktop"),
            Self::Thread(_) => f.write_str("cannot start a thread to keep the clipboard"),
            Self::Protocol(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(error) | Self::Disconnected(error) | Self::Thread(error) => Some(error),
            Self::Protocol(error) => error.source(),
            Self::Unsupported(_)
            | Self::NotPermitted(_)
            | Self::InvalidCombo(_)
            | Self::NoWindow(_)
            | Self::NotActivated(_)
            | Self::OutOfRange { .. }
            | Self::NoKeycode(_) => None,
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Accessibility => {
                "macOS has not given the Accessibility permission to the app that runs letme; \
                 allow it in System Settings, Privacy & Security, Accessibility"
            }
        })
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Keyboard => "keyboard",
            Self::Pointer => "pointer",
            Self::Focus => "window focus",
            Self::Clipboard => "clipboard",
        })
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;

    #[test]
    fn messages_name_what_failed() {
        let unsupported = Error::Unsupported(Capability::Focus);
        assert_eq!(
            unsupported.to_string(),
            "this desktop offers no way to control the window focus"
        );
        let invalid = Error::InvalidCombo("ctrl+".to_owned());
        assert_eq!(invalid.to_string(), r#"not a key combination: "ctrl+""#);
        let missing = Error::NoWindow(Window::class("firefox"));
        assert_eq!(missing.to_string(), r#"no window has the class "firefox""#);
        let no_keycode = Error::NoKeycode(Key::Char('é'));
        let expected = "the keyboard layout lacks é and has no free keycode to put it on";
        assert_eq!(no_keycode.to_string(), expected);
        let not_permitted = Error::NotPermitted(Permission::Accessibility);
        let accessibility = "macOS has not given the Accessibility permission to the app that \
                             runs letme; allow it in System Settings, Privacy & Security, \
                             Accessibility";
        assert_eq!(not_permitted.to_string(), accessibility);
    }

    #[test]
    fn the_cause_is_the_source_not_part_of_the_message() {
        let error = Error::Connect(io::Error::new(io::ErrorKind::NotFound, "no socket"));
        assert_eq!(error.to_string(), "cannot connect to the desktop");
        assert_eq!(
            error.source().map(ToString::to_string),
            Some("no socket".to_owned())
        );
    }

    #[test]
    fn a_protocol_error_shows_its_message_once_and_its_cause_as_the_source() {
        let cause = io::Error::new(io::ErrorKind::OutOfMemory, "no memory");
        let error = Error::Protocol(ProtocolError::caused_by("cannot make a pipe", cause));
        assert_eq!(error.to_string(), "cannot make a pipe");
        assert_eq!(
            error.source().map(ToString::to_string),
            Some("no memory".to_owned())
        );
    }
}
