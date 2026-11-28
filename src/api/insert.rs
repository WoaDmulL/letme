use crate::Combo;

/// How [`LetMe::insert_with`](crate::LetMe::insert_with) puts text in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Insert {
    /// What [`LetMe::insert`](crate::LetMe::insert) does: types text of at most 64 characters,
    /// without `\n` or `\t`, that the keyboard can type, and pastes other text.
    #[default]
    Auto,
    /// Types the text, as [`LetMe::type_text`](crate::LetMe::type_text) does. For a remote
    /// desktop client, which a paste does not reach.
    Type,
    /// Pastes with the keys [`LetMe::paste`](crate::LetMe::paste) presses, then puts back what
    /// the clipboard held. For a field that changes typed text, such as an address bar that
    /// completes it or an input method.
    Paste,
    /// [`Insert::Paste`] with these keys.
    PasteWith(Combo),
}
