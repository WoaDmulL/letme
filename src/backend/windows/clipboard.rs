use std::str;
use std::thread;
use std::time::{Duration, Instant};

use letme_sys::{ClipboardData, OpenClipboard};

use super::{html_format, refused};
use crate::backend::{Clipboard, timing};
use crate::{Content, Error, PNG_MIME, ProtocolError, Result, TEXT_MIME};

const HTML_MIME: &str = "text/html";
const RTF_MIME: &str = "text/rtf";
/// `AbiWord` offers RTF under both names.
const RTF_OTHER_MIME: &str = "application/rtf";

/// The name of the format apps put PNG images in.
const PNG_FORMAT: &str = "PNG";
const HTML_FORMAT: &str = "HTML Format";
const RTF_FORMAT: &str = "Rich Text Format";

const NOT_UTF8: &str = "the clipboard text is not UTF-8";
const HTML_TOO_LARGE: &str = "the HTML is too large for the offsets of HTML Format";
const MALFORMED_HTML: &str = "the header of the clipboard's HTML Format is malformed";

/// The clipboard functions. Windows keeps what is written, so nothing has to keep serving it.
/// Text is `CF_UNICODETEXT`, a PNG image the registered format `PNG`, HTML `HTML Format`, RTF
/// (`text/rtf` or `application/rtf`) `Rich Text Format`, and any other type the format registered
/// under its name. [`Clipboard::save`] names a standard format by its constant (`CF_DIB`) and a
/// registered one by its name, so [`Clipboard::restore`] writes back the bytes it saved.
pub(crate) struct WindowsClipboard;

/// A format as `letme` reads and writes it.
#[derive(Debug, PartialEq, Eq)]
enum Format {
    /// `CF_UNICODETEXT`, turned from and into UTF-8.
    Text,
    /// `HTML Format`: written with its header, read as the document after it.
    Html(u32),
    /// Any other format, byte for byte.
    Bytes(u32),
}

impl Clipboard for WindowsClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        let data = clipboard_data(&content)?;
        let mut clipboard = open()?;
        clipboard.empty().map_err(refused)?;
        clipboard.set(data).map_err(refused)
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        let format = format_for(mime)?;
        let clipboard = open()?;
        match format {
            Format::Text => Ok(clipboard.text().map_err(refused)?.map(String::into_bytes)),
            Format::Html(format) => {
                let data = clipboard.get(format).map_err(refused)?;
                data.as_deref().map(html_document).transpose()
            }
            Format::Bytes(format) => clipboard.get(format).map_err(refused),
        }
    }

    /// Every format whose data is a memory block, except those Windows converts from another
    /// saved one. Bitmaps, palettes and metafiles are GDI objects that only their owner can copy;
    /// Windows makes `CF_BITMAP` again from the saved `CF_DIB`.
    fn save(&mut self) -> Result<Vec<Content>> {
        let clipboard = open()?;
        let mut saved = Vec::new();
        for format in clipboard.formats().map_err(refused)? {
            let Some(name) = letme_sys::format_name(format) else {
                continue;
            };
            if let Some(data) = clipboard.get(format).map_err(refused)? {
                saved.push(Content::new(name, data));
            }
        }
        Ok(saved)
    }

    /// Empty data cannot go back: Windows keeps none.
    fn restore(&mut self, saved: Vec<Content>) -> Result<()> {
        let mut formats = Vec::with_capacity(saved.len());
        for content in saved.iter().filter(|content| !content.data().is_empty()) {
            let format = letme_sys::format_named(content.mime()).map_err(refused)?;
            formats.push(ClipboardData::new(format, content.data()).map_err(refused)?);
        }
        let mut clipboard = open()?;
        clipboard.empty().map_err(refused)?;
        for data in formats {
            clipboard.set(data).map_err(refused)?;
        }
        Ok(())
    }

    fn wait_for_reader(&mut self, timeout: Duration) {
        thread::sleep(timing::PASTE_FETCH.min(timeout));
    }
}

fn clipboard_data(content: &Content) -> Result<ClipboardData> {
    let data = match format_for(content.mime())? {
        Format::Text => {
            let text = str::from_utf8(content.data())
                .map_err(|_not_utf8| Error::Protocol(ProtocolError::new(NOT_UTF8)))?;
            ClipboardData::text(text)
        }
        Format::Html(format) => {
            let html = html_format::encode(content.data())
                .ok_or_else(|| Error::Protocol(ProtocolError::new(HTML_TOO_LARGE)))?;
            ClipboardData::new(format, &html)
        }
        Format::Bytes(format) => ClipboardData::new(format, content.data()),
    };
    data.map_err(refused)
}

fn format_for(mime: &str) -> Result<Format> {
    let name = match mime {
        TEXT_MIME => return Ok(Format::Text),
        HTML_MIME => return registered(HTML_FORMAT).map(Format::Html),
        PNG_MIME => PNG_FORMAT,
        RTF_MIME | RTF_OTHER_MIME => RTF_FORMAT,
        other => other,
    };
    registered(name).map(Format::Bytes)
}

fn registered(name: &str) -> Result<u32> {
    letme_sys::format_named(name).map_err(refused)
}

/// Another program can have the clipboard open, as a clipboard manager does after each change,
/// so opening it is tried again for a while.
fn open() -> Result<OpenClipboard> {
    let deadline = timing::deadline(timing::CLIPBOARD_OPEN);
    let mut timed_out = false;
    let opened = OpenClipboard::new(|| {
        timed_out = Instant::now() >= deadline;
        if !timed_out {
            thread::sleep(timing::CLIPBOARD_OPEN_POLL);
        }
        !timed_out
    });
    opened.map_err(|error| {
        if timed_out {
            let message = "another program keeps the clipboard open";
            Error::Protocol(ProtocolError::caused_by(message, error))
        } else {
            refused(error)
        }
    })
}

fn html_document(data: &[u8]) -> Result<Vec<u8>> {
    let document = html_format::decode(data)
        .ok_or_else(|| Error::Protocol(ProtocolError::new(MALFORMED_HTML)))?;
    Ok(document.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_unicode_text_and_png_the_registered_png_format() {
        assert_eq!(format_for(TEXT_MIME).unwrap(), Format::Text);
        let png = letme_sys::format_named("PNG").unwrap();
        assert_eq!(format_for(PNG_MIME).unwrap(), Format::Bytes(png));
    }

    #[test]
    fn html_and_rtf_are_the_formats_windows_apps_use() {
        let html = letme_sys::format_named("HTML Format").unwrap();
        assert_eq!(format_for("text/html").unwrap(), Format::Html(html));
        let rtf = letme_sys::format_named("Rich Text Format").unwrap();
        assert_eq!(format_for("text/rtf").unwrap(), Format::Bytes(rtf));
        assert_eq!(format_for("application/rtf").unwrap(), Format::Bytes(rtf));
    }

    #[test]
    fn another_mime_type_is_the_format_registered_under_its_name() {
        let custom = letme_sys::format_named("application/x-letme").unwrap();
        let custom_format = format_for("application/x-letme").unwrap();
        assert_eq!(custom_format, Format::Bytes(custom));
        assert_ne!(
            format_for("image/png").unwrap(),
            format_for("image/jpeg").unwrap()
        );
    }

    #[test]
    fn a_saved_format_is_restored_under_the_name_it_was_saved_with() {
        for format in [8, letme_sys::format_named("HTML Format").unwrap()] {
            let name = letme_sys::format_name(format).unwrap();
            assert_eq!(letme_sys::format_named(&name).unwrap(), format, "{name}");
        }
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn what_is_written_reads_back_by_its_mime_type() {
        let mut clipboard = WindowsClipboard;
        clipboard.write(Content::text("héllo 🎉")).unwrap();
        assert_eq!(clipboard.read(TEXT_MIME).unwrap(), Some("héllo 🎉".into()));
        assert_eq!(clipboard.read(PNG_MIME).unwrap(), None);
        clipboard.write(Content::png(vec![0x89, b'P', 0])).unwrap();
        assert_eq!(clipboard.read(PNG_MIME).unwrap(), Some(vec![0x89, b'P', 0]));
        assert_eq!(clipboard.read(TEXT_MIME).unwrap(), None);
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn html_goes_into_html_format_and_reads_back_as_its_document() {
        let mut clipboard = WindowsClipboard;
        let html = "<b>héllo</b>".as_bytes();
        clipboard
            .write(Content::new("text/html", html.to_vec()))
            .unwrap();
        let data = clipboard.read(HTML_FORMAT).unwrap();
        assert_eq!(data, html_format::encode(html));
        let document = "<html>\r\n<body>\r\n<!--StartFragment--><b>héllo</b><!--EndFragment-->\r\n</body>\r\n</html>";
        let read = clipboard.read("text/html").unwrap();
        assert_eq!(read.as_deref(), Some(document.as_bytes()));
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn html_format_without_a_header_fails_to_read_as_html() {
        let mut clipboard = WindowsClipboard;
        let headless = Content::new(HTML_FORMAT, b"<b>no header</b>".to_vec());
        clipboard.write(headless).unwrap();
        let result = clipboard.read("text/html");
        assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn rtf_goes_into_rich_text_format_byte_for_byte() {
        let mut clipboard = WindowsClipboard;
        let rtf = br"{\rtf1 {\b bold} plain}".to_vec();
        clipboard
            .write(Content::new("text/rtf", rtf.clone()))
            .unwrap();
        assert_eq!(clipboard.read(RTF_FORMAT).unwrap().as_ref(), Some(&rtf));
        assert_eq!(clipboard.read("application/rtf").unwrap(), Some(rtf));
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn restore_writes_back_the_html_and_rtf_bytes_it_saved() {
        let mut clipboard = WindowsClipboard;
        let html = b"Version:1.0\nStartHTML:-1\nEndHTML:-1\nStartFragment:88\nEndFragment:96\n\
            <!--StartFragment--><b>x</b><!--EndFragment-->";
        let rtf = br"{\rtf1 x}";
        let written = vec![
            Content::new(HTML_FORMAT, html.to_vec()),
            Content::new(RTF_FORMAT, rtf.to_vec()),
        ];
        clipboard.restore(written.clone()).unwrap();
        let saved = clipboard.save().unwrap();
        assert_eq!(saved, written);
        clipboard.write(Content::text("between")).unwrap();
        clipboard.restore(saved).unwrap();
        assert_eq!(
            clipboard.read(HTML_FORMAT).unwrap().as_deref(),
            Some(&html[..])
        );
        assert_eq!(
            clipboard.read("text/html").unwrap().as_deref(),
            Some(&b"<b>x</b>"[..])
        );
        assert_eq!(
            clipboard.read("text/rtf").unwrap().as_deref(),
            Some(&rtf[..])
        );
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn text_that_is_not_utf8_is_refused() {
        let result = WindowsClipboard.write(Content::new(TEXT_MIME, vec![b'a', 0xFF]));
        assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn a_refused_write_leaves_the_clipboard_as_it_was() {
        let mut clipboard = WindowsClipboard;
        clipboard.write(Content::text("kept")).unwrap();
        let refused = [
            Content::new(TEXT_MIME, vec![b'a', 0xFF]),
            Content::text("a\0b"),
            Content::png(Vec::new()),
        ];
        for content in refused {
            let mime = content.mime().to_owned();
            assert!(clipboard.write(content).is_err(), "{mime}");
            let kept = clipboard.read(TEXT_MIME).unwrap();
            assert_eq!(kept, Some(b"kept".to_vec()), "{mime}");
        }
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn restore_puts_back_every_saved_format_and_an_empty_save_empties() {
        let mut clipboard = WindowsClipboard;
        clipboard.write(Content::text("saved")).unwrap();
        let saved = clipboard.save().unwrap();
        assert!(
            saved
                .iter()
                .any(|content| content.mime() == "CF_UNICODETEXT"),
            "{saved:?}"
        );
        clipboard.write(Content::png(vec![1, 2, 3])).unwrap();
        clipboard.restore(saved).unwrap();
        assert_eq!(clipboard.read(TEXT_MIME).unwrap(), Some(b"saved".to_vec()));
        assert_eq!(clipboard.read(PNG_MIME).unwrap(), None);
        clipboard.restore(Vec::new()).unwrap();
        assert_eq!(clipboard.read(TEXT_MIME).unwrap(), None);
        assert!(clipboard.save().unwrap().is_empty());
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn save_leaves_out_the_text_formats_windows_converts_from_the_saved_one() {
        let mut clipboard = WindowsClipboard;
        clipboard.write(Content::text("saved")).unwrap();
        let saved = clipboard.save().unwrap();
        let names: Vec<&str> = saved.iter().map(Content::mime).collect();
        assert!(names.contains(&"CF_UNICODETEXT"), "{names:?}");
        assert!(!names.contains(&"CF_TEXT"), "{names:?}");
        assert!(!names.contains(&"CF_OEMTEXT"), "{names:?}");
    }
}
