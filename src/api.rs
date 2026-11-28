mod combo;
mod content;
mod error;
mod insert;
mod key;
mod letme;
mod options;
mod pointer;
mod session;
mod window;

pub use combo::{Combo, IntoCombo};
pub use content::{Content, PNG_MIME, TEXT_MIME};
pub use error::{Blocked, Capability, Error, Operation, Permission, ProtocolError, Result};
pub use insert::Insert;
pub use key::{FunctionKey, Key, Modifier, Named};
pub use letme::LetMe;
pub use options::{Options, Persist};
pub use pointer::Button;
pub use session::Session;
pub use window::Window;
pub(crate) use window::{WindowMatch, same_class};

#[cfg(test)]
mod tests {
    use super::*;

    fn is_send_and_sync<T: Send + Sync>() {}
    fn is_send<T: Send>() {}

    #[test]
    fn public_types_cross_threads() {
        is_send_and_sync::<Blocked>();
        is_send_and_sync::<Button>();
        is_send_and_sync::<Capability>();
        is_send_and_sync::<Combo>();
        is_send_and_sync::<Content>();
        is_send_and_sync::<Error>();
        is_send_and_sync::<Insert>();
        is_send_and_sync::<Key>();
        is_send_and_sync::<Operation>();
        is_send_and_sync::<Options>();
        is_send_and_sync::<Persist>();
        is_send_and_sync::<Permission>();
        is_send_and_sync::<Window>();
        is_send::<Session>();
    }
}
