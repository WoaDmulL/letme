use std::thread;
use std::time::Duration;

use letme_sys::PasteboardType;

use super::refused;
use crate::backend::{Clipboard, timing};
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

    /// Each type by its uniform type identifier, but file promises: `letme` cannot keep the
    /// source app's promise, so written back they are data no app can use.
    fn save(&mut self) -> Result<Vec<Content>> {
        let mut saved = Vec::new();
        let types = letme_sys::pasteboard_types().map_err(refused)?;
        for identifier in types.into_iter().filter(|kind| !is_promise(kind)) {
            let kind = PasteboardType::Identifier(&identifier);
            if let Some(data) = letme_sys::read_pasteboard(kind).map_err(refused)? {
                saved.push(Content::new(identifier, data));
            }
        }
        Ok(saved)
    }

    fn wait_for_reader(&mut self, timeout: Duration) {
        thread::sleep(timing::PASTEBOARD_READ.min(timeout));
    }

    fn restore(&mut self, saved: Vec<Content>) -> Result<()> {
        let pieces: Vec<(PasteboardType<'_>, &[u8])> = saved
            .iter()
            .map(|content| (PasteboardType::Identifier(content.mime()), content.data()))
            .collect();
        letme_sys::write_pasteboard_types(&pieces).map_err(refused)
    }
}

/// The types `NSFilePromiseProvider` and the older promise API write.
fn is_promise(identifier: &str) -> bool {
    identifier.starts_with("com.apple.pasteboard.promised-")
        || identifier.starts_with("com.apple.NSFilePromise")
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
    fn file_promises_are_not_saved_but_aliases_are() {
        assert!(is_promise("com.apple.pasteboard.promised-file-url"));
        assert!(is_promise("com.apple.NSFilePromiseItemMetaData"));
        assert!(!is_promise("public.utf8-plain-text"));
        assert!(!is_promise(
            "dyn.ah62d4rv4gu8yc6durvwwa3xmrvw1gkdusm1044pxqyuha2pxsvw0e55bsmwca7d3sbwu"
        ));
    }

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
