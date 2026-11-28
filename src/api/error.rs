use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::api::WindowMatch;
use crate::{Combo, Key, Window};

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The desktop offers no way to provide this capability. Every function that needs the
    /// capability can return it. When the desktop provides the capability but not one function
    /// of it, the error is [`Error::UnsupportedOperation`].
    Unsupported(Capability),
    /// The desktop provides the capability, but not this operation of it:
    /// [`LetMe::can`](crate::LetMe::can) says `true`, and this call still cannot work.
    UnsupportedOperation(Operation),
    /// The system has not given `letme` a permission it needs. Every function that needs the
    /// permission can return it, until the user gives it.
    NotPermitted(Permission),
    /// The desktop refuses the input `letme` sends while it is in a state the user can end, such
    /// as a locked screen. Nothing needs to be given to `letme`: the same call works once that
    /// state ends.
    Blocked(Blocked),
    /// The text is not a key combination, or the combination repeats a modifier as its key.
    /// [`LetMe::press`](crate::LetMe::press) and [`Combo::new`](crate::Combo::new) return it.
    InvalidCombo(String),
    /// [`LetMe::focus`](crate::LetMe::focus) found no window that matches.
    NoWindow(Window),
    /// The window manager did not activate the window [`LetMe::focus`](crate::LetMe::focus)
    /// found. Window managers can refuse: qtile does for a hidden scratchpad window.
    NotActivated(Window),
    /// The desktop cannot place the pointer at this position.
    #[non_exhaustive]
    OutOfRange { x: i32, y: i32 },
    /// The keyboard layout lacks the key, and `letme` cannot put it on one: no free keycode is
    /// left, or uinput sends a US keyboard's keys only.
    NoKeycode(Key),
    /// The user held a modifier key down for longer than `letme` waits for its release. The
    /// desktop adds held modifiers to the keys and clicks `letme` sends, so a held Super turns
    /// `v` into Super+V. Keys, clicks, scrolling, pasting and inserting can return it.
    ModifierHeld,
    /// `letme` could not connect to the desktop: no socket, or refused credentials.
    /// The first call of a session returns it.
    Connect(io::Error),
    /// The system would not start a thread that `letme` needs for the clipboard or the session
    /// bus.
    Thread(io::Error),
    /// The connection to the desktop broke, or the desktop removed the input devices it gave
    /// `letme` and gave no others. Any call can return it; the next call through
    /// [`LetMe`](crate::LetMe) connects again.
    Disconnected(io::Error),
    /// The app that owns the clipboard did not answer a read in time. `letme` keeps no connection
    /// to that app, so the session stays as it is, and the next read asks the app again.
    NoAnswer,
    /// The desktop rejected a request, sent something `letme` cannot read, or did not answer.
    Protocol(ProtocolError),
    /// [`LetMe::configure`](crate::LetMe::configure) came after a call connected the global
    /// session. Its options stay those it first connected with, also when it connects again.
    AlreadyConnected,
    /// The file [`Options::uinput_keymap`](crate::Options::uinput_keymap) names cannot be read
    /// (`cause`), or holds no XKB keymap `letme` can read. Connecting with uinput on returns it.
    #[non_exhaustive]
    Keymap {
        file: PathBuf,
        cause: Option<io::Error>,
    },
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
    /// Linux lets a process make a keyboard or mouse through `/dev/uinput` only with write
    /// access to it, which by default only root has. A udev rule gives it to a group:
    /// `KERNEL=="uinput", GROUP="input", MODE="0660", OPTIONS+="static_node=uinput"`.
    Uinput,
    /// GNOME and KDE let an app send keys and pointer events, and use the clipboard without a
    /// window, only through a remote desktop session the user allows in the portal's dialog.
    /// The next call that needs it opens the dialog again.
    RemoteDesktop,
    /// Windows drops the keys and pointer events that a program sends to a window of a program
    /// with more privileges, such as one run as administrator, unless the sender runs as
    /// administrator too. Keys, clicks, scrolling, pasting and inserting can return it.
    Elevation,
}

/// Why the desktop refuses input for now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Blocked {
    /// macOS drops the keys a program posts while an app has Secure Input on, as a password field
    /// and a terminal's Secure Keyboard Entry do. Keys, pasting and inserting can return it.
    SecureInput,
    /// The EIS server of GNOME or KDE keeps the device `letme` sends to paused for longer than
    /// `letme` waits. KDE pauses it while the screen is locked. Keys, pointer events, pasting and
    /// inserting can return it.
    InputPaused,
    /// Windows sends keys and pointer events only to the desktop that has the input. A UAC
    /// prompt, the lock screen and the Ctrl+Alt+Del screen take it while they are up, and a
    /// program outside the user's desktop, such as a service, never has it. Keys, pointer moves,
    /// clicks, scrolling, pasting, inserting and focus can return it.
    InputDesktop,
}

/// An operation that a capability can lack on a desktop that provides the capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Operation {
    /// [`LetMe::move_to`](crate::LetMe::move_to). The uinput pointer has buttons and the wheel
    /// only, and an EIS server can give only pointers that move by an offset.
    MoveTo,
    /// [`LetMe::move_by`](crate::LetMe::move_by). The uinput pointer has buttons and the wheel
    /// only, and an EIS server can give only pointers that move to a position.
    MoveBy,
    /// [`LetMe::click`](crate::LetMe::click), on an EIS server whose pointers have no buttons.
    Click,
    /// [`LetMe::scroll`](crate::LetMe::scroll), on an EIS server whose pointers have no wheel.
    Scroll,
    /// [`LetMe::focus`](crate::LetMe::focus) of a [`Window::pid`]. wlroots compositors do not tell
    /// clients which process owns a window.
    FocusByPid,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(capability) => {
                write!(f, "this desktop offers no way to control the {capability}")
            }
            Self::UnsupportedOperation(operation) => operation.fmt(f),
            Self::NotPermitted(permission) => permission.fmt(f),
            Self::Blocked(blocked) => blocked.fmt(f),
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
                "the keyboard layout lacks {}, and letme has no key to put it on",
                Combo::from(*key)
            ),
            Self::ModifierHeld => f.write_str(
                "a modifier key is held down, and it would change what letme sends; release it",
            ),
            Self::Connect(_) => f.write_str("cannot connect to the desktop"),
            Self::Disconnected(_) => f.write_str("lost the connection to the desktop"),
            Self::Thread(_) => f.write_str("cannot start a thread to keep the clipboard"),
            Self::NoAnswer => f.write_str(
                "the app that owns the clipboard did not answer in time; try again, or copy the \
                 data again",
            ),
            Self::Protocol(error) => error.fmt(f),
            Self::AlreadyConnected => f.write_str(
                "the session has connected, so its options cannot change; call \
                 LetMe::configure before any other LetMe call",
            ),
            Self::Keymap {
                file,
                cause: Some(_),
            } => write!(f, "cannot read the keymap file {}", file.display()),
            Self::Keymap { file, cause: None } => write!(
                f,
                "the file {} holds no XKB keymap letme can read",
                file.display()
            ),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(error)
            | Self::Disconnected(error)
            | Self::Thread(error)
            | Self::Keymap {
                cause: Some(error), ..
            } => Some(error),
            Self::Protocol(error) => error.source(),
            Self::Unsupported(_)
            | Self::UnsupportedOperation(_)
            | Self::NotPermitted(_)
            | Self::Blocked(_)
            | Self::InvalidCombo(_)
            | Self::NoWindow(_)
            | Self::NotActivated(_)
            | Self::OutOfRange { .. }
            | Self::NoKeycode(_)
            | Self::ModifierHeld
            | Self::NoAnswer
            | Self::AlreadyConnected
            | Self::Keymap { cause: None, .. } => None,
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
            Self::Uinput => {
                "letme cannot open /dev/uinput; give your user write access to it, such as with a \
                 udev rule that gives it to the input group, and your user that group"
            }
            Self::RemoteDesktop => {
                "the desktop has not allowed remote control; allow it in the dialog the desktop \
                 shows the first time input or the clipboard is used"
            }
            Self::Elevation => {
                "the window runs with more privileges than letme (as administrator), and Windows \
                 drops the input letme sends it; run letme as administrator too"
            }
        })
    }
}

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SecureInput => {
                "macOS drops the keys letme sends while Secure Input is on; leave the password \
                 field, or turn off Secure Keyboard Entry in the terminal"
            }
            Self::InputPaused => {
                "the desktop keeps the input letme sends paused, as KDE does while the screen is \
                 locked; unlock the screen"
            }
            Self::InputDesktop => {
                "Windows gives the input to another desktop: a UAC prompt, the lock screen or the \
                 Ctrl+Alt+Del screen is up, or letme runs outside the user's desktop; close the \
                 prompt or unlock the screen, or run letme in the user's session"
            }
        })
    }
}

impl fmt::Display for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MoveTo => "the pointer letme has on this desktop cannot move to a position",
            Self::MoveBy => "the pointer letme has on this desktop cannot move by an offset",
            Self::Click => "the pointer letme has on this desktop has no buttons",
            Self::Scroll => "the pointer letme has on this desktop has no wheel",
            Self::FocusByPid => {
                "this desktop does not tell which process owns a window; focus the window by its \
                 title or class"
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
        let cases = [
            (
                Error::Unsupported(Capability::Focus),
                "this desktop offers no way to control the window focus",
            ),
            (
                Error::InvalidCombo("ctrl+".to_owned()),
                r#"not a key combination: "ctrl+""#,
            ),
            (
                Error::NoWindow(Window::class("firefox")),
                r#"no window has the class "firefox""#,
            ),
            (
                Error::NoKeycode(Key::Char('é')),
                "the keyboard layout lacks é, and letme has no key to put it on",
            ),
            (
                Error::NotPermitted(Permission::Accessibility),
                "macOS has not given the Accessibility permission to the app that runs letme; \
                 allow it in System Settings, Privacy & Security, Accessibility",
            ),
            (
                Error::NotPermitted(Permission::Uinput),
                "letme cannot open /dev/uinput; give your user write access to it, such as with a \
                 udev rule that gives it to the input group, and your user that group",
            ),
            (
                Error::NotPermitted(Permission::RemoteDesktop),
                "the desktop has not allowed remote control; allow it in the dialog the desktop \
                 shows the first time input or the clipboard is used",
            ),
            (
                Error::NotPermitted(Permission::Elevation),
                "the window runs with more privileges than letme (as administrator), and Windows \
                 drops the input letme sends it; run letme as administrator too",
            ),
            (
                Error::Blocked(Blocked::SecureInput),
                "macOS drops the keys letme sends while Secure Input is on; leave the password \
                 field, or turn off Secure Keyboard Entry in the terminal",
            ),
            (
                Error::Blocked(Blocked::InputPaused),
                "the desktop keeps the input letme sends paused, as KDE does while the screen is \
                 locked; unlock the screen",
            ),
            (
                Error::Blocked(Blocked::InputDesktop),
                "Windows gives the input to another desktop: a UAC prompt, the lock screen or the \
                 Ctrl+Alt+Del screen is up, or letme runs outside the user's desktop; close the \
                 prompt or unlock the screen, or run letme in the user's session",
            ),
            (
                Error::NoAnswer,
                "the app that owns the clipboard did not answer in time; try again, or copy the \
                 data again",
            ),
        ];
        expect_messages(cases);
    }

    #[test]
    fn an_unsupported_operation_names_what_the_capability_lacks() {
        let cases = [
            (
                Error::UnsupportedOperation(Operation::MoveTo),
                "the pointer letme has on this desktop cannot move to a position",
            ),
            (
                Error::UnsupportedOperation(Operation::MoveBy),
                "the pointer letme has on this desktop cannot move by an offset",
            ),
            (
                Error::UnsupportedOperation(Operation::Click),
                "the pointer letme has on this desktop has no buttons",
            ),
            (
                Error::UnsupportedOperation(Operation::Scroll),
                "the pointer letme has on this desktop has no wheel",
            ),
            (
                Error::UnsupportedOperation(Operation::FocusByPid),
                "this desktop does not tell which process owns a window; focus the window by its \
                 title or class",
            ),
        ];
        expect_messages(cases);
    }

    fn expect_messages<const N: usize>(cases: [(Error, &str); N]) {
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected, "{error:?}");
            assert!(error.source().is_none(), "{error:?}");
        }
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
    fn a_keymap_error_names_the_file_and_gives_why_it_cannot_be_read_as_the_source() {
        let cause = io::Error::from(io::ErrorKind::NotFound);
        let unreadable = Error::Keymap {
            file: PathBuf::from("/keymaps/de.xkb"),
            cause: Some(cause),
        };
        let cannot_read = "cannot read the keymap file /keymaps/de.xkb";
        assert_eq!(unreadable.to_string(), cannot_read);
        assert!(unreadable.source().is_some());
        let unparsable = Error::Keymap {
            file: PathBuf::from("/keymaps/de.xkb"),
            cause: None,
        };
        let no_keymap = "the file /keymaps/de.xkb holds no XKB keymap letme can read";
        assert_eq!(unparsable.to_string(), no_keymap);
        assert!(unparsable.source().is_none());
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
