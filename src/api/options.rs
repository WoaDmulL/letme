use std::path::PathBuf;
use std::time::Duration;

use super::same_class;
use crate::Combo;
use crate::backend::{self, timing};

/// How a session connects and behaves. [`Options::default`] is `letme`'s own behavior, without
/// the environment's settings; [`Options::from_env`] adds them.
///
/// ```no_run
/// use letme::{LetMe, Options, Persist};
///
/// let options = Options::default()
///     .app_name("notes-sync")
///     .persist(Persist::WhileRunning)
///     .paste_keys("my-terminal", "ctrl+shift+v".parse()?);
/// LetMe::configure(options)?;
/// LetMe::paste("hello")?;
/// # Ok::<(), letme::Error>(())
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Options {
    pub(crate) uinput: bool,
    pub(crate) app_name: String,
    pub(crate) persist: Persist,
    pub(crate) token_file: Option<PathBuf>,
    pub(crate) modifier_release: Duration,
    pub(crate) focus_wait: Duration,
    pub(crate) portal_dialog: Duration,
    pub(crate) uinput_keymap: Option<PathBuf>,
    pub(crate) paste_keys: Vec<(String, Combo)>,
}

/// How long GNOME and KDE keep the permission the user gives in the portal's dialog. These are
/// the `RemoteDesktop` portal's `persist_mode` 0, 1 and 2.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Persist {
    /// Each remote desktop session opens the dialog.
    Never,
    /// The portal keeps the permission only for the session bus connection that asked, and
    /// `letme` connects again for each remote desktop session, so the next one opens the dialog
    /// too. No restore token is kept.
    WhileRunning,
    /// Until the user revokes it. The restore token in [`Options::token_file`] lets the next
    /// session, in this process or a later one, start without the dialog.
    #[default]
    UntilRevoked,
}

/// The name the desktop shows for `letme`'s clients and devices.
const APP_NAME: &str = "letme";

impl Default for Options {
    fn default() -> Self {
        Self {
            uinput: false,
            app_name: APP_NAME.to_owned(),
            persist: Persist::default(),
            token_file: None,
            modifier_release: timing::MODIFIER_RELEASE,
            focus_wait: timing::FOCUS_WAIT,
            portal_dialog: timing::PORTAL_DIALOG,
            uinput_keymap: None,
            paste_keys: Vec::new(),
        }
    }
}

impl Options {
    /// The defaults with the environment's settings: `LETME_UINPUT=1` turns on
    /// [`Options::uinput`], and `LETME_UINPUT_KEYMAP` names [`Options::uinput_keymap`].
    /// [`Session::connect`](crate::Session::connect) uses them, and so does
    /// [`LetMe`](crate::LetMe) without [`LetMe::configure`](crate::LetMe::configure).
    #[must_use]
    pub fn from_env() -> Self {
        backend::options_from_env()
    }

    /// Adds a keyboard and a pointer through `/dev/uinput` on Linux, where the desktop offers
    /// none. Its keys reach the desktop through the desktop's own layout, so they are a US
    /// layout's unless [`Options::uinput_keymap`] names the desktop's.
    #[must_use]
    pub fn uinput(mut self, enabled: bool) -> Self {
        self.uinput = enabled;
        self
    }

    /// The name KDE shows in its prompt to allow input, and the uinput devices' names:
    /// `"{name} keyboard"` and `"{name} pointer"`. It also names the directory of the default
    /// [`Options::token_file`] and the files of the `KWin` scripts.
    #[must_use]
    pub fn app_name(mut self, name: impl Into<String>) -> Self {
        self.app_name = name.into();
        self
    }

    #[must_use]
    pub fn persist(mut self, persist: Persist) -> Self {
        self.persist = persist;
        self
    }

    /// Where the restore token of [`Persist::UntilRevoked`] stays between runs. Anyone who can
    /// read it can start a session as this app. The default is
    /// `$XDG_STATE_HOME/<app_name>/restore-token`, or `~/.local/state/<app_name>/restore-token`;
    /// there is none when `app_name` is not one file name.
    #[must_use]
    pub fn token_file(mut self, file: impl Into<PathBuf>) -> Self {
        self.token_file = Some(file.into());
        self
    }

    /// How long keys, clicks and scrolling wait for the user to let go of the modifier keys
    /// before they fail with [`Error::ModifierHeld`](crate::Error::ModifierHeld).
    #[must_use]
    pub fn modifier_release(mut self, wait: Duration) -> Self {
        self.modifier_release = wait;
        self
    }

    /// How long [`LetMe::focus`](crate::LetMe::focus) waits for the window manager to activate
    /// the window before it fails with [`Error::NotActivated`](crate::Error::NotActivated).
    #[must_use]
    pub fn focus_wait(mut self, wait: Duration) -> Self {
        self.focus_wait = wait;
        self
    }

    /// How long the first input or clipboard call on GNOME or KDE waits for the user to answer
    /// the portal's dialog before it fails with
    /// [`Error::NotPermitted`](crate::Error::NotPermitted).
    #[must_use]
    pub fn portal_dialog(mut self, wait: Duration) -> Self {
        self.portal_dialog = wait;
        self
    }

    /// An XKB keymap file for [`Options::uinput`]: the output of
    /// `xkbcli compile-keymap --layout de` or `xkbcomp $DISPLAY -`, the same layout the desktop
    /// uses. uinput then types the keys of that keymap's first layout group, and assumes Caps
    /// Lock is off. Connecting fails with [`Error::Keymap`](crate::Error::Keymap) when uinput is
    /// on and the file cannot be read or holds no keymap.
    #[must_use]
    pub fn uinput_keymap(mut self, file: impl Into<PathBuf>) -> Self {
        self.uinput_keymap = Some(file.into());
        self
    }

    /// On X11, a window whose `WM_CLASS` instance or class name is `window_class`, in any
    /// case, pastes with `combo` in [`LetMe::paste`](crate::LetMe::paste) and
    /// [`LetMe::insert`](crate::LetMe::insert), before the terminals `letme` knows. A later call
    /// for the same class replaces the combo. Elsewhere `letme` cannot tell which window has
    /// the focus: use [`LetMe::paste_with`](crate::LetMe::paste_with).
    #[must_use]
    pub fn paste_keys(mut self, window_class: impl Into<String>, combo: Combo) -> Self {
        let window_class = window_class.into();
        self.paste_keys
            .retain(|(class, _)| !same_class(class, &window_class));
        self.paste_keys.push((window_class, combo));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_are_letmes_own_behavior() {
        let options = Options::default();
        assert!(!options.uinput);
        assert_eq!(options.app_name, "letme");
        assert_eq!(options.persist, Persist::UntilRevoked);
        assert_eq!(options.token_file, None);
        assert_eq!(options.modifier_release, timing::MODIFIER_RELEASE);
        assert_eq!(options.focus_wait, timing::FOCUS_WAIT);
        assert_eq!(options.portal_dialog, timing::PORTAL_DIALOG);
        assert_eq!(options.uinput_keymap, None);
        assert!(options.paste_keys.is_empty());
    }

    #[test]
    fn paste_keys_for_a_class_given_again_replace_the_first() {
        let shift: Combo = "ctrl+shift+v".parse().unwrap();
        let insert: Combo = "shift+insert".parse().unwrap();
        let options = Options::default()
            .paste_keys("MyTerm", shift.clone())
            .paste_keys("other", shift.clone())
            .paste_keys("myterm", insert.clone());
        let expected = vec![("other".to_owned(), shift), ("myterm".to_owned(), insert)];
        assert_eq!(options.paste_keys, expected);
    }
}
