pub const TEXT_MIME: &str = "text/plain;charset=utf-8";
pub const PNG_MIME: &str = "image/png";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    mime: String,
    data: Vec<u8>,
}

impl Content {
    pub fn new(mime: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            mime: mime.into(),
            data,
        }
    }

    #[must_use]
    pub fn text(text: &str) -> Self {
        Self::new(TEXT_MIME, text.as_bytes().to_vec())
    }

    /// `data` is an encoded PNG file, not raw pixels.
    #[must_use]
    pub fn png(data: Vec<u8>) -> Self {
        Self::new(PNG_MIME, data)
    }

    #[must_use]
    pub fn mime(&self) -> &str {
        &self.mime
    }

    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    #[must_use]
    pub fn into_data(self) -> Vec<u8> {
        self.data
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_png_carry_their_mime_type() {
        let text = Content::text("hi");
        assert_eq!((text.mime(), text.data()), (TEXT_MIME, b"hi".as_slice()));
        let png = Content::png(vec![0x89]);
        assert_eq!(png.mime(), PNG_MIME);
        assert_eq!(png.into_data(), [0x89]);
    }
}
