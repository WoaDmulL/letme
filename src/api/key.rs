#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Key {
    /// The key that types this character in the active layout. In a shortcut, a Latin letter
    /// means the key that apps read as that letter, so Ctrl+V also pastes on a Cyrillic layout.
    Char(char),
    Named(Named),
    Modifier(Modifier),
}

/// Keys that type no printable character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Named {
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Left,
    Right,
    Up,
    Down,
    Function(FunctionKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Modifier {
    Shift,
    Control,
    /// Option on macOS.
    Alt,
    /// The Windows key; Command on macOS.
    Super,
}

/// F1 to F24.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionKey(u8);

impl FunctionKey {
    #[must_use]
    pub fn new(number: u8) -> Option<Self> {
        (1..=24).contains(&number).then_some(Self(number))
    }

    #[must_use]
    pub fn number(self) -> u8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_keys_are_f1_to_f24() {
        assert_eq!(FunctionKey::new(1).map(FunctionKey::number), Some(1));
        assert_eq!(FunctionKey::new(24).map(FunctionKey::number), Some(24));
        assert_eq!(FunctionKey::new(0), None);
        assert_eq!(FunctionKey::new(25), None);
    }
}
