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

#[cfg(target_os = "macos")]
/// How long `paste` on macOS waits after the paste keys, since macOS tells no one when an app
/// reads the pasteboard. An app reads when it handles the key, on its next run loop turn: an app
/// that is not busy does so well within this, a busy one can take longer. Not yet measured on a
/// Mac.
pub(crate) const PASTEBOARD_READ: Duration = Duration::from_millis(300);

#[cfg(target_os = "linux")]
/// How long a new uinput device waits before its first event. The compositor opens a device once
/// udev announces it, and misses the events sent before that. An estimate, not measured.
pub(crate) const UINPUT_SETTLE: Duration = Duration::from_millis(300);

#[cfg(target_os = "linux")]
/// How long uinput waits once no key or button is held. The device goes when the process ends,
/// and the events the compositor has not read yet go with it. An estimate, not measured.
pub(crate) const UINPUT_DRAIN: Duration = Duration::from_millis(50);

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
/// How long the X server or the Wayland compositor may take to answer a request, or the setup of
/// an X11 connection. A display server answers within milliseconds, a busy one within a second or
/// two. A client that grabs the X server holds every other client's answers until it lets go,
/// which window managers do within moments. Only a hung server, or a stale `DISPLAY` whose socket
/// still takes connections, takes this long.
pub(crate) const DISPLAY_REPLY: Duration = Duration::from_secs(5);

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

#[cfg(windows)]
/// How long `paste` waits for the target app to fetch the text on Windows, where no program
/// learns when another reads the clipboard. The app reads it when it handles the paste keys, on
/// its next message loop turn: within milliseconds on an idle desktop, while a busy browser or
/// Electron app can take a few hundred. Espanso waits as long before it restores the clipboard.
pub(crate) const PASTE_FETCH: Duration = Duration::from_millis(300);

#[cfg(windows)]
/// How long the clipboard functions wait for another program to close the clipboard. A program
/// keeps it open only while it copies data in or out, a few milliseconds, but a clipboard manager
/// copies out every format of each new clipboard.
pub(crate) const CLIPBOARD_OPEN: Duration = Duration::from_millis(500);

#[cfg(windows)]
/// How often the clipboard functions try to open the clipboard again.
pub(crate) const CLIPBOARD_OPEN_POLL: Duration = Duration::from_millis(5);

/// How long keys and clicks wait for the user to let go of modifier keys, unless
/// [`Options::modifier_release`](crate::Options::modifier_release) says otherwise. A hotkey that
/// runs `letme` is still held when `letme` starts, and people release it within a few hundred
/// milliseconds.
pub(crate) const MODIFIER_RELEASE: Duration = Duration::from_secs(2);

/// How often keys and clicks check whether the user still holds a modifier key.
pub(crate) const MODIFIER_POLL: Duration = Duration::from_millis(10);

/// How long `focus` waits for the window manager to activate the window, unless
/// [`Options::focus_wait`](crate::Options::focus_wait) says otherwise. Window managers do it on
/// their next event loop turn; one that refuses (focus stealing prevention) never does. On
/// macOS the app comes to the front and focuses the raised window when it handles the request on
/// its next run loop turn; a hung app never does.
pub(crate) const FOCUS_WAIT: Duration = Duration::from_secs(1);

/// How often `focus` checks whether the window is active yet.
pub(crate) const FOCUS_POLL: Duration = Duration::from_millis(10);

#[cfg(target_os = "linux")]
/// How long a call on the session bus waits for its answer. Services answer within milliseconds,
/// and the portal answers a request at once, before its dialog; the bus starts a service that
/// does not run yet within a second or two. The D-Bus libraries wait 25 s, but a service that
/// takes seconds hangs.
pub(crate) const BUS_REPLY: Duration = Duration::from_secs(5);

#[cfg(target_os = "linux")]
/// How long finding out what the session bus offers may take. It runs before the first call of
/// any kind, so it must stay short: a bus answers at once, and the portal answers its properties
/// within milliseconds once it runs.
pub(crate) const PORTAL_PROBE: Duration = Duration::from_secs(2);

/// How long starting a remote desktop session waits for the user to answer the portal's dialog,
/// unless [`Options::portal_dialog`](crate::Options::portal_dialog) says otherwise. People read
/// it and choose within a minute or two; with a valid restore token the portal answers without a
/// dialog, at once. The requests before it, which open no dialog, wait as long.
pub(crate) const PORTAL_DIALOG: Duration = Duration::from_secs(120);

#[cfg(target_os = "linux")]
/// How long a libei client waits for an EIS server to answer: the handshake, and
/// `ei_connection.sync`, which a server answers once it has handled the requests before it. Only
/// a hung server takes this long.
pub(crate) const EIS_REPLY: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
/// How long keys and pointer events wait for an EIS server to resume a paused device. A server
/// resumes a new device once the client says it is ready, which libei 1.6.0's demo server does at
/// once, and may pause one whenever it stops taking input; one that stays paused gets an error.
pub(crate) const DEVICE_RESUME: Duration = Duration::from_secs(2);

#[cfg(all(test, target_os = "linux"))]
/// How long the scripted EIS server stops reading in the test of a server that falls behind. The
/// client's 20 000 frames, about 1 MB, fill the socket buffer within a few milliseconds of it.
pub(crate) const EIS_SERVER_STALL: Duration = Duration::from_millis(300);

#[cfg(all(test, unix, not(target_os = "macos")))]
/// How long the tests of a scripted server that never answers wait for it. Nothing answers, so
/// any wait ends at its deadline, and a short one keeps the tests fast.
pub(crate) const SILENT_SERVER_REPLY: Duration = Duration::from_millis(50);

#[cfg(test)]
/// How long a test waits for `LetMe::can` while another thread's call holds the session. It
/// answers as soon as the session has connected; only one that waits for the call takes this
/// long.
pub(crate) const CAN_ANSWER: Duration = Duration::from_secs(2);
