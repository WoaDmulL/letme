use std::time::{Duration, Instant};

/// When a wait that starts now ends. The waits here are seconds, so the sum cannot overflow.
pub(crate) fn deadline(wait: Duration) -> Instant {
    Instant::now() + wait
}

/// The target app asks the new clipboard owner for the data on its next event loop turn. A paste
/// before then can insert the previous clipboard content.
pub(crate) const CLIPBOARD_SETTLE: Duration = Duration::from_millis(30);

/// How long a paste waits for the target app to fetch the text. It returns as soon as the app
/// has. Most apps fetch within milliseconds; a busy app can take much longer.
pub(crate) const PASTE_READ: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
/// How long `paste` on Wayland waits for another read once the app may have read: the source
/// cannot tell the app from a clipboard manager, so `paste` returns once reads stop this long. An
/// app reads within milliseconds of the paste keys.
pub(crate) const PASTE_LINGER: Duration = Duration::from_millis(100);

#[cfg(all(unix, not(target_os = "macos")))]
/// How long one side of a clipboard transfer waits for the other: a read for the owner to answer,
/// an owner for the reader to take the next piece. The X server answers at once when nobody owns
/// the clipboard, so only a hung app makes a transfer wait this long.
pub(crate) const SELECTION_REPLY: Duration = Duration::from_secs(2);

#[cfg(all(unix, not(target_os = "macos")))]
/// How long typing waits after putting keysyms on spare keycodes. An X11 app refreshes its keymap
/// after the change notice, and a key that arrives before the refresh is read with the old keymap
/// (seen with Tk: the press read `NoSymbol`, the release the new keysym). One wait covers a whole
/// run of text.
pub(crate) const REMAP_APPLY: Duration = Duration::from_millis(50);

#[cfg(all(unix, not(target_os = "macos")))]
/// How long a remapped keycode, or a Wayland keymap, stays after its last key event. An X11 app,
/// under `XWayland` too, translates a key event with the keymap it fetches after the event
/// arrives, so a change sooner makes the app read the new keysym. 100 ms covers Tk, GTK and Qt on
/// an idle desktop, and Tk and GTK under `XWayland`.
pub(crate) const REMAP_SETTLE: Duration = Duration::from_millis(100);

/// How long `focus` waits for the window manager to activate the window. Window managers do it
/// on their next event loop turn; one that refuses (focus stealing prevention) never does. On
/// macOS the app comes to the front and focuses the raised window when it handles the request on
/// its next run loop turn; a hung app never does.
pub(crate) const FOCUS_WAIT: Duration = Duration::from_secs(1);

/// How often `focus` checks whether the window is active yet.
pub(crate) const FOCUS_POLL: Duration = Duration::from_millis(10);
