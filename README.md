# letme

*Let me* type, paste, move, focus and control.

One cross-platform API and command line tool for keyboard, mouse, window and clipboard control,
written in Rust with no third-party dependencies.

> [!NOTE]
> **Early development (0.1).** The API may change before 1.0. See [where it works](#where-it-works)
> for what is done.

## Features

- `type` writes any Unicode text, whatever keyboard layout is active. The end-to-end tests type
  `héllo wörld ñ € 🎉`, 200 CJK characters, text with a Russian layout active on X11, and text
  into X11 apps under XWayland. On GNOME it types only the layout's characters.
- On Wayland, `letme` sends `ctrl+s` on the S key and `!` as `shift+1`: on Sway as a US keyboard
  does, on GNOME and KDE on the keys of the active layout. Apps that read key codes rather than
  characters, such as VS Code shortcuts or a browser's `KeyboardEvent.code`, see the usual keys.
- `paste` puts the text on the clipboard and presses Ctrl+V (Cmd+V on macOS, Ctrl+Shift+V in an
  X11 terminal). On X11 and Wayland it returns once the app has read the text, so the next step
  needs no `sleep`. `insert` types short text and pastes the rest, then puts the clipboard back.
- `focus` finds a window by title, class or process id (not on Sway) and returns once that window
  is active, so the next `type` goes to it. If the window manager refuses, `focus` fails with
  `NotActivated`.
- On X11, Windows and macOS, keys, clicks and scrolling wait until you let go of the hotkey that
  started them, so a held Super does not turn `v` into Super+V. After 2 seconds they fail with
  `ModifierHeld`.
- On Wayland and Windows, `move` takes a position on any monitor. A position off every monitor,
  such as a gap between two, fails with `OutOfRange`.
- What works differs between platforms. `LetMe::can` asks what the desktop supports, and every
  failure is a `letme::Error` variant a program can match, such as `NoWindow`,
  `Unsupported(Capability)` or `NotPermitted`.
- It uses no third-party crates and links no X11, Wayland, D-Bus or libei library: it implements
  these protocols itself, over Unix sockets. Only `letme-sys`, in the same repository, has
  `unsafe` code, for the few system calls `std` lacks.

`letme` only sends input, to the desktop it runs on. It does not record keys, listen for hotkeys
or take screenshots.

## Where it works

| Platform | Keyboard | Pointer | Focus | Clipboard | Needs |
|---|---|---|---|---|---|
| X11 | tested | tested | tested | tested | nothing |
| Sway | tested | tested | tested, no `--pid` | tested | nothing |
| KDE Plasma | tested | tested | tested | tested | permission, asked for in a dialog |
| GNOME | tested, the layout's characters only | tested | no | tested | permission, asked for in a dialog |
| Hyprland, niri, Qtile on Wayland | untested | untested | untested, no `--pid` | untested | nothing |
| Windows | tested under Wine | tested under Wine | tested under Wine | tested under Wine | nothing; an elevated window needs `letme` elevated too |
| macOS | written | written | written | tested under Darling | the Accessibility permission |
| Other Linux desktops, with `LETME_UINPUT=1` | written, US keys or a keymap file's | written, buttons and wheel only | no | no | write access to `/dev/uinput` |

"Tested" means the end-to-end tests pass. They run locally in a container, not in CI: on Xvfb
with openbox, on headless Sway 1.12 with XWayland, on headless mutter 51.1, and on KWin 6.8.3 with
a virtual output, against a recorder window that logs every event. On GNOME and KDE the tests
grant the permission beforehand. Hyprland, niri and Qtile implement the same Wayland protocols as
Sway. Darling and Wine run macOS and Windows programs on Linux. The macOS code has not run on a
real Mac, and the Windows code has not run on Windows.

On Wayland, `paste` cannot tell a terminal from other windows: see [limitations](#limitations).

Planned: `focus` on GNOME, through a GNOME Shell extension.

## Compared with other tools

From each tool's docs, source and issue tracker, as of 2026-11-27:

| Tool | Form | Runs on | Typing | Pointer | Focus | Clipboard | Needs | Latest release |
|---|---|---|---|---|---|---|---|---|
| `letme` | CLI, Rust library | X11, Sway, KDE, GNOME: tested. Windows: tested under Wine. Hyprland, niri, Qtile: untested. macOS, other Linux desktops through uinput: written | any Unicode; the layout's characters on GNOME; US ASCII or a keymap file's through uinput | absolute, relative; any monitor on Wayland and Windows; buttons and wheel only through uinput | title, class, pid (no pid on Sway, none on GNOME); waits, fails if refused | any type | nothing; a portal dialog on KDE, GNOME; Accessibility on macOS; `/dev/uinput` access for uinput | 0.1, git only |
| xdotool | CLI, C library | X11; XWayland apps | any Unicode | absolute, relative | title, class, pid; can wait | no | libX11, libXtst, libxkbcommon | 4.20260303.1, 2026-03 |
| xclip | CLI | X11 | no | no | no | any type, one per run | libX11, libXmu | 0.13, 2016-09 |
| wtype | CLI | compositors with virtual-keyboard: Sway, Hyprland, niri, COSMIC; not GNOME or KDE | any Unicode | no | no | no | libwayland, libxkbcommon | 0.5, 2026-10 |
| ydotool | CLI and daemon | any Linux desktop, through uinput | US ASCII | relative; absolute needs acceleration off | no | no | `ydotoold`; `/dev/uinput`, usually root | 1.0.4, 2023-01 |
| dotool | CLI | any Linux desktop, through uinput | the layout's characters | absolute as a fraction of the screen, relative | no | no | `/dev/uinput`, `input` group | 1.6, date unknown |
| wlrctl | CLI | compositors with the wlr protocols | ASCII | relative | app id, title | no | libwayland, libxkbcommon | 0.2.2, 2023-05 |
| wl-clipboard | CLI | Wayland; GNOME through a popup window | no | no | no | any type, one per run | libwayland | 2.3.0, 2026-03 |
| kdotool | CLI, Rust library | KDE Plasma 6 | no | no | title, class, pid | no | KWin scripting | 0.3.0, 2026-09 |
| wdotool | CLI, Rust library | wlroots compositors; KDE, GNOME experimental; uinput | any Unicode on wlroots, the layout's characters elsewhere | absolute on one monitor, relative | title, class, pid; GNOME needs an extension | no | libwayland, libxkbcommon; a portal dialog on KDE, GNOME | 0.5.3, 2026-05 |
| enigo | Rust library | Windows, macOS, X11; Wayland, libei experimental | any Unicode | absolute (one monitor on Wayland), relative | no | no | libxkbcommon on Linux; Accessibility on macOS | 0.6.1, 2025-08 |
| arboard | Rust library | Windows, macOS, X11; Wayland with data-control | no | no | no | text, HTML, images, files | unknown | 3.7.0, 2026-10 |
| PyAutoGUI | Python library | Windows, macOS, X11 | ASCII; other characters are skipped | absolute, relative; primary monitor only | Windows only | no | Linux: python3-xlib, scrot, tk | 0.9.54, 2023-05 |
| AutoHotkey | scripting language | Windows | any Unicode | absolute, relative | title, class, exe, pid; can wait | any type | nothing; admin windows need admin or UI Access | 2.0.32, 2026-11 |
| osascript | CLI for AppleScript | macOS | the layout's characters | `click at`; moves unknown | apps by name or bundle id | any type | Accessibility, Automation | ships with macOS |
| cliclick | CLI | macOS | the layout's characters | absolute, relative; no scroll | no | no | Accessibility | 5.1, 2022-08 |
| Hammerspoon | macOS app, Lua | macOS 13 and later | any Unicode | absolute | apps by name, bundle id or pid; windows | any type | Accessibility | 1.1.1, 2026-02; v1 unmaintained |

## Quick start

You need Rust 1.85 or newer, and a platform from [where it works](#where-it-works).

```sh
cargo install --git https://github.com/WoaDmulL/letme
letme --help
```

Run this, then click into any text field within two seconds:

```sh
sleep 2; letme type 'Hello from letme! 🎉'
```

The text appears in that field.

## Command line

```sh
letme focus --class firefox   # activate Firefox
letme press ctrl+l            # select the address bar
letme type example.org
letme press enter
```

| Command | What it does |
|---|---|
| `letme type "héllo"` | Types the text. |
| `letme paste "a long text"` | Pastes the text through the clipboard, faster than typing it. `--keys ctrl+shift+v` presses other keys. |
| `letme insert "text"` | Types short text, pastes the rest and puts the clipboard back. |
| `letme press ctrl+shift+t` | Presses a key combination. `control` does the same. |
| `letme move 640 400` | Moves the pointer. `--by` moves it from where it is. |
| `letme click right` | Clicks `left` (the default), `middle`, `right`, `back` or `forward`. |
| `letme scroll 0 3` | Scrolls by wheel steps; positive is right and down. |
| `letme focus --class firefox` | Activates a window by `--class`, `--title` or `--pid`. |
| `letme copy < file` | Puts stdin on the clipboard. `--mime image/png` for other types; `--foreground` below. |
| `letme read > file` | Writes the clipboard to stdout. `--mime` picks the type. |

On X11 and Wayland, `copy`, `paste` and `insert` leave a `letme` process in the background that
serves the clipboard until another program copies; `copy --foreground` serves it itself. On GNOME
that process also keeps the remote desktop session and its screen-sharing indicator.

A key combination is modifiers and one key, joined by `+`:

- modifiers: `ctrl`, `shift`, `alt` (or `option`), `super` (or `cmd`, `win`)
- keys: any character, `space`, `enter`, `tab`, `esc`, `backspace`, `delete`, `insert`, `home`,
  `end`, `pageup`, `pagedown`, `left`, `right`, `up`, `down`, `f1` to `f24`

Errors go to stderr. The exit code is 1 when the desktop could not do it, and 2 when the
arguments are wrong:

```console
$ letme focus --class no-such-app
letme: no window has the class "no-such-app"
$ letme press ctrl+
letme: not a key combination: "ctrl+"
```

## Library

```toml
[dependencies]
letme = { git = "https://github.com/WoaDmulL/letme" }
```

```rust,no_run
use letme::{LetMe, Window};

fn main() -> letme::Result<()> {
    LetMe::focus(Window::class("firefox"))?;
    LetMe::press("ctrl+l")?;
    LetMe::type_text("example.org\n")?;
    Ok(())
}
```

`LetMe` connects on first use and keeps one connection for the process. When the connection
breaks, the next call connects again. Any thread can call it. `Session` is the same API on a
connection you own.

Each failure is a variant of `letme::Error`, so a program can react to it:

```rust,no_run
use letme::{Error, LetMe, Window};

fn main() -> letme::Result<()> {
    match LetMe::focus(Window::title("Inbox")) {
        Ok(()) => LetMe::press("ctrl+n"),
        Err(Error::NoWindow(_)) => {
            eprintln!("open the mail app first");
            Ok(())
        }
        Err(error) => Err(error),
    }
}
```

The clipboard holds text or any other type. This pastes the clipboard's text in upper case:

```rust,no_run
use letme::LetMe;

fn main() -> letme::Result<()> {
    if let Some(text) = LetMe::read_text()? {
        LetMe::paste(&text.to_uppercase())?;
    }
    Ok(())
}
```

`LetMe::insert_with` always types or always pastes, and `LetMe::clear_clipboard` empties the
clipboard.

`LetMe::can(Capability::Focus)` tells you whether the desktop offers a capability before you
rely on it.

`Options` sets the name KDE shows in its dialog, how long the permission lasts, the waits, uinput
and paste keys. Pass it to `LetMe::configure` before the first call, or to `Session::connect_with`:

```rust,no_run
use letme::{LetMe, Options, Persist};

fn main() -> letme::Result<()> {
    LetMe::configure(Options::from_env().app_name("notes-sync").persist(Persist::WhileRunning))?;
    LetMe::paste("hello")?;
    Ok(())
}
```

## Limitations

- On Wayland, `paste` cannot tell whether the window is a terminal. Use
  `paste --keys ctrl+shift+v` there.
- On GNOME and KDE, the desktop asks in a dialog whether `letme` may control it, and the first
  call waits up to two minutes for the answer. `letme` keeps the portal's restore token in
  `$XDG_STATE_HOME/letme/restore-token`, so later commands may skip the dialog.
- On GNOME, `type` fails with `NoKeycode` on a character the keyboard layout lacks, and `insert`
  pastes text with such characters. On KDE, `press` refuses a shortcut on such a character.
- A window manager can refuse to activate a window. qtile refuses for a hidden scratchpad.
  `focus` then fails with "the window manager did not activate the window".
- On Windows, input fails with `Blocked` while a UAC prompt or the lock screen is up.
- On macOS and Windows, `paste` cannot tell when the app has read the text, so it waits 300 ms.
- Through `/dev/uinput`, `letme` cannot read the keyboard layout. It types a US keyboard's keys, or
  those of the XKB keymap file `LETME_UINPUT_KEYMAP` names, and assumes Caps Lock is off.
- On X11 and Wayland the library keeps the clipboard only while your program runs.
  `LetMe::keep_clipboard` waits until another program copies.
- A clipboard manager keeps its own copy of what `clear_clipboard` empties, and may put it back.

## Contributing

Report bugs and ask questions in [GitHub issues](https://github.com/WoaDmulL/letme/issues). Pull
requests are welcome: run `just check` (formatting, lints and tests) before you send one.

## License

[MIT](LICENSE)
