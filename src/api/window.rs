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
    /// Matches when the title contains this text.
    pub fn title(text: impl Into<String>) -> Self {
        Self(WindowMatch::Title(text.into()))
    }

    /// `WM_CLASS` on X11, the app id on Wayland, the bundle id on macOS and the executable name on
    /// Windows.
    pub fn class(class: impl Into<String>) -> Self {
        Self(WindowMatch::Class(class.into()))
    }

    /// Unsupported on Wayland: Wayland does not tell clients which process owns a window.
    #[must_use]
    pub fn pid(pid: u32) -> Self {
        Self(WindowMatch::Pid(pid))
    }
}
