use std::io;
use std::ptr;

use super::Object;
use super::cf::{self, Owned};
use super::objc;

// NSPasteboard.h
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    safe static NSPasteboardTypeString: Object;
    safe static NSPasteboardTypePNG: Object;
}

// UTType.h in LaunchServices
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    safe static kUTTagClassMIMEType: Object;
    fn UTTypeCreatePreferredIdentifierForTag(
        class: Object,
        tag: Object,
        conforming_to: Object,
    ) -> Object;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PasteboardType<'a> {
    /// `NSPasteboardTypeString`: UTF-8 text.
    Text,
    /// `NSPasteboardTypePNG`.
    Png,
    /// The uniform type identifier macOS gives this MIME type.
    Mime(&'a str),
}

/// Replaces what the general pasteboard holds with `data` as `kind`.
pub fn write_pasteboard(kind: PasteboardType<'_>, data: &[u8]) -> io::Result<()> {
    objc::with_pool(|| {
        let pasteboard = general_pasteboard()?;
        let kind = TypeName::new(kind)?;
        let data = objc::data(data)?;
        // SAFETY: `- (NSInteger)clearContents` on a live pasteboard; the change count is not
        // needed.
        unsafe { objc::integer(pasteboard, c"clearContents") };
        // SAFETY: `- (BOOL)setData:(NSData *)data forType:(NSPasteboardType)type`, with a live
        // `NSData` and a live `NSString`.
        let stored = unsafe {
            objc::bool_with_objects(pasteboard, c"setData:forType:", data, kind.as_object())
        };
        if stored {
            Ok(())
        } else {
            Err(io::Error::other("the pasteboard refused the data"))
        }
    })
}

/// What the general pasteboard holds as `kind`; `None` when it holds nothing of that type.
pub fn read_pasteboard(kind: PasteboardType<'_>) -> io::Result<Option<Vec<u8>>> {
    objc::with_pool(|| {
        let pasteboard = general_pasteboard()?;
        let kind = TypeName::new(kind)?;
        // SAFETY: `- (NSData *)dataForType:(NSPasteboardType)type`, with a live `NSString`.
        let data =
            unsafe { objc::object_with_object(pasteboard, c"dataForType:", kind.as_object()) };
        if data.is_null() {
            return Ok(None);
        }
        // SAFETY: `data` is an autoreleased `NSData` that the pool keeps alive.
        Ok(Some(unsafe { objc::data_bytes(data) }))
    })
}

fn general_pasteboard() -> io::Result<Object> {
    let class = objc::class(c"NSPasteboard")?;
    // SAFETY: `+ (NSPasteboard *)generalPasteboard`.
    let pasteboard = unsafe { objc::object(class, c"generalPasteboard") };
    if pasteboard.is_null() {
        return Err(io::Error::other("AppKit has no general pasteboard"));
    }
    Ok(pasteboard)
}

enum TypeName {
    Constant(Object),
    Made(Owned),
}

impl TypeName {
    fn new(kind: PasteboardType<'_>) -> io::Result<Self> {
        match kind {
            PasteboardType::Text => Ok(Self::Constant(NSPasteboardTypeString)),
            PasteboardType::Png => Ok(Self::Constant(NSPasteboardTypePNG)),
            PasteboardType::Mime(mime) => for_mime(mime).map(Self::Made),
        }
    }

    fn as_object(&self) -> Object {
        match self {
            Self::Constant(name) => *name,
            Self::Made(name) => name.as_object(),
        }
    }
}

/// The type identifier macOS gives `mime`: a MIME type it does not know gets a dynamic one
/// (`dyn.…`). Darling gives none, and the MIME type itself names the type there.
fn for_mime(mime: &str) -> io::Result<Owned> {
    let mime = cf::string(mime)?;
    // SAFETY: the tag class is the constant for MIME types, the tag is a live CFString, and no
    // conformance is asked for.
    let identifier = unsafe {
        UTTypeCreatePreferredIdentifierForTag(kUTTagClassMIMEType, mime.as_object(), ptr::null())
    };
    // SAFETY: a Create function hands over the reference it returns.
    Ok(unsafe { Owned::new(identifier) }.unwrap_or(mime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn what_is_written_reads_back() {
        write_pasteboard(PasteboardType::Text, "héllo 🎉".as_bytes()).unwrap();
        let read = read_pasteboard(PasteboardType::Text).unwrap();
        assert_eq!(read.as_deref(), Some("héllo 🎉".as_bytes()));
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn bytes_round_trip_whole_with_their_nuls() {
        let bytes = [0x89, b'P', b'N', b'G', 0, 0, 0xFF];
        write_pasteboard(PasteboardType::Png, &bytes).unwrap();
        assert_eq!(
            read_pasteboard(PasteboardType::Png).unwrap().as_deref(),
            Some(&bytes[..])
        );
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn a_type_that_was_not_written_reads_as_none() {
        write_pasteboard(PasteboardType::Text, b"text only").unwrap();
        assert_eq!(
            read_pasteboard(PasteboardType::Mime("text/html")).unwrap(),
            None
        );
    }
}
