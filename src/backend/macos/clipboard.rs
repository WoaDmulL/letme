use letme_sys::PasteboardType;

use super::refused;
use crate::backend::Clipboard;
use crate::{Content, PNG_MIME, Result, TEXT_MIME};

/// The general pasteboard. macOS keeps what is written, so nothing has to keep serving it.
pub(crate) struct MacosClipboard;

impl Clipboard for MacosClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        letme_sys::write_pasteboard(pasteboard_type(content.mime()), content.data())
            .map_err(refused)
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        letme_sys::read_pasteboard(pasteboard_type(mime)).map_err(refused)
    }
}

fn pasteboard_type(mime: &str) -> PasteboardType<'_> {
    match mime {
        TEXT_MIME => PasteboardType::Text,
        PNG_MIME => PasteboardType::Png,
        other => PasteboardType::Mime(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_png_use_the_pasteboard_types_appkit_names() {
        assert_eq!(pasteboard_type(TEXT_MIME), PasteboardType::Text);
        assert_eq!(pasteboard_type(PNG_MIME), PasteboardType::Png);
        assert_eq!(
            pasteboard_type("text/html"),
            PasteboardType::Mime("text/html")
        );
    }
}
