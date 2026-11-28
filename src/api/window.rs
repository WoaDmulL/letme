/// When several windows match, the platform picks the one to activate.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Window(pub(crate) WindowMatch);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum WindowMatch {
    Title(String),
    Class(String),
    Pid(u32),
}

impl Window {
    /// Matches when the title contains this text, in the same case.
    pub fn title(text: impl Into<String>) -> Self {
        Self(WindowMatch::Title(text.into()))
    }

    /// Matches a window whose class is this text in any case: either part of `WM_CLASS` on X11,
    /// the app id on Wayland, the bundle id on macOS, and the executable name, with or without
    /// `.exe`, on Windows.
    pub fn class(class: impl Into<String>) -> Self {
        Self(WindowMatch::Class(class.into()))
    }

    /// On wlroots compositors, which do not tell clients which process owns a window,
    /// [`LetMe::focus`](crate::LetMe::focus) fails with
    /// [`Error::UnsupportedOperation`](crate::Error::UnsupportedOperation).
    #[must_use]
    pub fn pid(pid: u32) -> Self {
        Self(WindowMatch::Pid(pid))
    }
}

/// Every comparison of a window class goes through this, so case counts nowhere.
pub(crate) fn same_class(wanted: &str, class: &str) -> bool {
    class.to_lowercase() == wanted.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_matches_in_any_case_and_only_whole() {
        assert!(same_class("alacritty", "Alacritty"));
        assert!(same_class("ÉDITEUR", "éditeur"));
        assert!(!same_class("alacritty", "alacritty-msg"));
        assert!(!same_class("term", "Alacritty"));
    }
}
