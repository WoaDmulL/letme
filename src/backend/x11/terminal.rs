//! Terminals take Ctrl+V as a key for the program inside them, and paste with Ctrl+Shift+V.

use super::Connection;
use super::focus::has_class;
use crate::proto::x11 as proto;
use crate::{Combo, Key, Modifier, Result};

/// The `WM_CLASS` names of terminals that paste the clipboard with Ctrl+Shift+V, in lower case.
/// `xterm` and `urxvt` paste only the primary selection, with Shift+Insert, so they are not here.
const TERMINALS: [&str; 33] = [
    "alacritty",
    "blackbox",
    "blackbox-terminal",
    "com.gexperts.tilix",
    "com.mitchellh.ghostty",
    "contour",
    "cool-retro-term",
    "deepin-terminal",
    "gnome-terminal",
    "gnome-terminal-server",
    "guake",
    "io.elementary.terminal",
    "kgx",
    "kitty",
    "konsole",
    "lxterminal",
    "mate-terminal",
    "org.contourterminal.contour",
    "org.gnome.console",
    "org.gnome.ptyxis",
    "org.wezfurlong.wezterm",
    "qterminal",
    "rio",
    "roxterm",
    "sakura",
    "st",
    "st-256color",
    "tabby",
    "terminator",
    "terminology",
    "tilda",
    "xfce4-terminal",
    "yakuake",
];

/// How many parents to climb from the focused window to the one with `WM_CLASS`: toolkits focus
/// a child of the top-level window at most a few levels down.
const MOST_PARENTS: usize = 8;

/// The combo `paste_keys` gives the active window's `WM_CLASS`, else Ctrl+Shift+V when it is a
/// terminal, else `None`.
pub(super) fn paste_combo(
    connection: &mut Connection,
    paste_keys: &[(String, Combo)],
) -> Result<Option<Combo>> {
    let Some(window) = active_window(connection)? else {
        return Ok(None);
    };
    let Some(class) = class_of(connection, window)? else {
        return Ok(None);
    };
    combo_for(&class, paste_keys)
}

/// `_NET_ACTIVE_WINDOW` when the window manager sets it, else the window with the keyboard focus.
fn active_window(connection: &mut Connection) -> Result<Option<u32>> {
    let atom = connection.atom("_NET_ACTIVE_WINDOW")?;
    let root = connection.root();
    let active = connection.property(root, atom, false)?.words();
    match active.first() {
        Some(&window) if window != proto::NONE => Ok(Some(window)),
        _ => connection.focused_window(),
    }
}

/// The `WM_CLASS` of `window` or the nearest parent that has one.
fn class_of(connection: &mut Connection, window: u32) -> Result<Option<Vec<u8>>> {
    let mut current = window;
    for _ in 0..MOST_PARENTS {
        let Some(class) = connection.window_property(current, proto::WM_CLASS)? else {
            return Ok(None);
        };
        if !class.value.is_empty() {
            return Ok(Some(class.value));
        }
        let reply = connection.call(proto::query_tree(current))?;
        match proto::read_parent(&reply) {
            Some(parent) if parent != proto::NONE && parent != connection.root() => {
                current = parent;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

fn combo_for(class: &[u8], paste_keys: &[(String, Combo)]) -> Result<Option<Combo>> {
    if let Some((_, combo)) = paste_keys.iter().find(|(name, _)| has_class(class, name)) {
        return Ok(Some(combo.clone()));
    }
    if !TERMINALS.iter().any(|terminal| has_class(class, terminal)) {
        return Ok(None);
    }
    let combo = Combo::new([Modifier::Control, Modifier::Shift], Key::Char('v'))?;
    Ok(Some(combo))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_terminal(class: &[u8]) -> bool {
        combo_for(class, &[]).unwrap().is_some()
    }

    #[test]
    fn a_terminal_is_known_by_its_instance_or_class_name() {
        assert!(is_terminal(b"kitty\0kitty\0"));
        assert!(is_terminal(b"gnome-terminal-server\0Gnome-terminal\0"));
        assert!(is_terminal(b"st-256color\0St\0"));
        assert!(!is_terminal(b"Navigator\0firefox\0"));
        assert!(!is_terminal(b"xterm\0XTerm\0"));
    }

    #[test]
    fn terminals_are_known_by_the_class_their_source_sets() {
        let classes: [&[u8]; 10] = [
            b"yakuake\0yakuake\0",
            b"tilda\0Tilda\0",
            b"io.elementary.terminal\0io.elementary.terminal\0",
            b"cool-retro-term\0cool-retro-term\0",
            b"Rio\0rio\0",
            b"tabby\0tabby\0",
            b"contour\0org.contourterminal.Contour\0",
            b"roxterm\0Roxterm\0",
            b"blackbox-terminal\0blackbox-terminal\0",
            b"blackbox\0blackbox\0",
        ];
        for class in classes {
            assert!(is_terminal(class), "{}", String::from_utf8_lossy(class));
        }
    }

    #[test]
    fn the_callers_paste_keys_come_before_the_terminals() {
        let insert: Combo = "shift+insert".parse().unwrap();
        let alt: Combo = "alt+v".parse().unwrap();
        let paste_keys = [
            ("XTerm".to_owned(), insert.clone()),
            ("kitty".to_owned(), alt.clone()),
            (String::new(), alt.clone()),
        ];
        let combo = |class: &[u8]| combo_for(class, &paste_keys).unwrap();
        assert_eq!(combo(b"xterm\0XTerm\0"), Some(insert));
        assert_eq!(combo(b"kitty\0kitty\0"), Some(alt));
        let terminal: Combo = "ctrl+shift+v".parse().unwrap();
        assert_eq!(combo(b"konsole\0konsole\0"), Some(terminal));
        assert_eq!(combo(b"Navigator\0firefox\0"), None);
    }

    #[test]
    fn a_class_matches_in_any_case_as_focus_matches_it() {
        let alt_v = Combo::new([Modifier::Alt], Key::Char('v')).unwrap();
        let paste_keys = [("ÉDITEUR".to_owned(), alt_v.clone())];
        assert_eq!(
            combo_for(b"\xc3\xa9diteur\0", &paste_keys).unwrap(),
            Some(alt_v)
        );
    }

    #[test]
    fn the_terminals_are_listed_in_lower_case() {
        assert!(TERMINALS.iter().all(|name| name.to_lowercase() == *name));
    }
}
