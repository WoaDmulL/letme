# letme

*Let me* type, paste, move, focus and control.

One cross-platform API and command line tool for keyboard, mouse, window and clipboard control,
written in Rust with zero dependencies.

> [!NOTE]
> **Early development (0.1).** `letme` works on X11. Support for Windows, macOS and Wayland is in
> development. The API can change before 1.0.

## Features

- **Types any character.** `é`, `ñ` and `🎉` arrive even when the layout has no key for them.
- **Follows the active layout.** With a second layout such as Russian active, `type hello` types `hello`.
- **Leaves no key pressed.** It releases every key it presses, even when a command fails halfway.
- **Waits for the window.** `focus` returns once the window is active, so the next `type` goes there.
- **Works with clipboard managers.** `paste` waits for the app you paste into, not for CopyQ or Klipper.
- **Reports what it cannot do.** When the desktop lacks a capability, the error names it.
- **Needs nothing else.** No dependencies, no `unsafe` code, no daemon, and on X11 no root.

## Quick start

You need Rust 1.85 or newer and, for now, an X11 session on Linux.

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
| `letme paste "a long text"` | Pastes the text through the clipboard, faster than typing it. |
| `letme press ctrl+shift+t` | Presses a key combination. `control` does the same. |
| `letme move 640 400` | Moves the pointer. `--by` moves it from where it is. |
| `letme click right` | Clicks `left` (the default), `middle`, `right`, `back` or `forward`. |
| `letme scroll 0 3` | Scrolls by wheel steps; positive is right and down. |
| `letme focus --class firefox` | Activates a window by `--class`, `--title` or `--pid`. |
| `letme copy < file` | Puts stdin on the clipboard. `--mime image/png` for other types. |
| `letme read > file` | Writes the clipboard to stdout. `--mime` picks the type. |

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

```rust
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

```rust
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

```rust
use letme::LetMe;

fn main() -> letme::Result<()> {
    if let Some(text) = LetMe::read_text()? {
        LetMe::paste(&text.to_uppercase())?;
    }
    Ok(())
}
```

`LetMe::can(Capability::Focus)` tells you whether the desktop offers a capability before you
rely on it.

## Platforms

| Platform | Status | Needs |
|---|---|---|
| X11 on Linux | works | nothing |
| Windows | planned | nothing; to control apps that run as administrator, `letme` must too |
| macOS | planned | the Accessibility permission |
| Sway, Hyprland, niri and other wlroots-based compositors | planned | nothing |
| KDE Plasma | planned | a one-time permission dialog |
| GNOME | planned | a one-time permission dialog; `focus` is not possible |
| other Wayland compositors | planned | access to `/dev/uinput`; `focus` is not possible |

## Limitations

- On X11 the clipboard empties when the program that copied exits. `letme copy` exits right away,
  so it does not keep the clipboard yet. The library keeps it while your program runs, and
  `letme paste` waits until the app has read it.
- With Caps Lock on, `type` writes letters in the opposite case.
- A window manager can refuse to activate a window. qtile refuses for a hidden scratchpad.
  `focus` then fails with "the window manager did not activate the window".
- On a Wayland session, `letme` does not use XWayland, which would reach only some apps.

`letme` only sends input. It does not record keys, listen for hotkeys or take screenshots, and it
controls only the desktop it runs on.

## Contributing

Report bugs and ask questions in [GitHub issues](https://github.com/WoaDmulL/letme/issues). Pull
requests are welcome: run `just check` (formatting, lints and tests) before you send one.

## License

[MIT](LICENSE)
