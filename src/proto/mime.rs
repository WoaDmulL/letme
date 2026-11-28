//! The names a clipboard type goes by, where apps name types by MIME type: Wayland, the Clipboard
//! portal, and X11 apps that name targets so.

use crate::{Content, TEXT_MIME};

/// The names text goes by besides [`TEXT_MIME`]: older apps and X11 apps under `XWayland` ask
/// for these.
const TEXT_NAMES: [&str; 2] = ["text/plain", "UTF8_STRING"];

/// `mime` and, for text, its other names.
pub(crate) fn names(mime: &str) -> Vec<&str> {
    let mut names = vec![mime];
    if mime == TEXT_MIME {
        names.extend(TEXT_NAMES);
    }
    names
}

/// The offered type to ask for: `mime` itself, or for text one of its other names.
pub(crate) fn pick<'a>(mime: &str, offered: &'a [String]) -> Option<&'a str> {
    names(mime)
        .into_iter()
        .find_map(|name| offered.iter().find(|offered| *offered == name))
        .map(String::as_str)
}

/// Each type the contents go by, with the index of the content it gives. Text goes by its other
/// names too, unless another content has that type of its own.
pub(crate) fn offered(contents: &[Content]) -> Vec<(&str, usize)> {
    let mut offered: Vec<(&str, usize)> = Vec::new();
    for (index, content) in contents.iter().enumerate() {
        for name in names(content.mime()) {
            let taken = offered.iter().any(|&(known, _)| known == name);
            let own_elsewhere =
                name != content.mime() && contents.iter().any(|other| other.mime() == name);
            if !taken && !own_elsewhere {
                offered.push((name, index));
            }
        }
    }
    offered
}

/// The content an app that asks for `mime` gets.
pub(crate) fn content_for<'a>(contents: &'a [Content], mime: &str) -> Option<&'a Content> {
    let (_, index) = offered(contents)
        .into_iter()
        .find(|&(offered, _)| offered == mime)?;
    contents.get(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_asked_for_by_another_name_when_its_own_is_missing() {
        let offered = ["UTF8_STRING".to_owned(), "image/png".to_owned()];
        assert_eq!(pick(TEXT_MIME, &offered), Some("UTF8_STRING"));
        assert_eq!(pick("image/png", &offered), Some("image/png"));
        assert_eq!(pick("image/jpeg", &offered), None);
    }

    #[test]
    fn text_is_offered_by_every_name() {
        let contents = [Content::text("hi"), Content::png(vec![])];
        let expected = [
            (TEXT_MIME, 0),
            ("text/plain", 0),
            ("UTF8_STRING", 0),
            ("image/png", 1),
        ];
        assert_eq!(offered(&contents), expected);
    }

    #[test]
    fn a_saved_type_keeps_its_own_content() {
        let contents = [
            Content::new("text/plain", b"plain".to_vec()),
            Content::text("utf-8"),
        ];
        let expected = [("text/plain", 0), (TEXT_MIME, 1), ("UTF8_STRING", 1)];
        assert_eq!(offered(&contents), expected);
        let plain = content_for(&contents, "text/plain").map(Content::data);
        assert_eq!(plain, Some(&b"plain"[..]));
        assert_eq!(content_for(&contents, "image/png"), None);
    }

    #[test]
    fn a_saved_type_keeps_its_own_content_after_the_text() {
        let contents = [
            Content::text("utf-8"),
            Content::new("text/plain", b"plain".to_vec()),
        ];
        let expected = [(TEXT_MIME, 0), ("UTF8_STRING", 0), ("text/plain", 1)];
        assert_eq!(offered(&contents), expected);
        let plain = content_for(&contents, "text/plain").map(Content::data);
        assert_eq!(plain, Some(&b"plain"[..]));
    }
}
