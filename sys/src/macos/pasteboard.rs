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
    /// A uniform type identifier, as [`pasteboard_types`] lists them.
    Identifier(&'a str),
}

/// Replaces what the general pasteboard holds with `data` as `kind`.
pub fn write_pasteboard(kind: PasteboardType<'_>, data: &[u8]) -> io::Result<()> {
    write_pasteboard_types(&[(kind, data)])
}

/// Replaces what the general pasteboard holds with each piece of data as its type. No pieces
/// empty it. Every piece is built before the pasteboard is cleared, so one that cannot be built
/// leaves the pasteboard as it was.
pub fn write_pasteboard_types(pieces: &[(PasteboardType<'_>, &[u8])]) -> io::Result<()> {
    objc::with_pool(|| {
        let pasteboard = general_pasteboard()?;
        let mut built = Vec::with_capacity(pieces.len());
        for &(kind, data) in pieces {
            built.push((TypeName::new(kind)?, objc::data(data)?));
        }
        // SAFETY: `- (NSInteger)clearContents` on a live pasteboard; the change count is not
        // needed.
        unsafe { objc::integer(pasteboard, c"clearContents") };
        for (kind, data) in built {
            // SAFETY: `- (BOOL)setData:(NSData *)data forType:(NSPasteboardType)type`, with a
            // live `NSData` and a live `NSString`.
            let stored = unsafe {
                objc::bool_with_objects(pasteboard, c"setData:forType:", data, kind.as_object())
            };
            if !stored {
                return Err(io::Error::other("the pasteboard refused the data"));
            }
        }
        Ok(())
    })
}

/// The uniform type identifier of each type the general pasteboard holds.
pub fn pasteboard_types() -> io::Result<Vec<String>> {
    objc::with_pool(|| {
        let pasteboard = general_pasteboard()?;
        // SAFETY: `- (NSArray<NSPasteboardType> *)types` on a live pasteboard.
        let types = unsafe { objc::object(pasteboard, c"types") };
        if types.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: `types` is an autoreleased `NSArray`, which is a `CFArray`, and the pool keeps
        // it alive.
        let names = unsafe { cf::array_values(types) };
        let mut identifiers = Vec::new();
        for name in names {
            // SAFETY: each value lives as long as the array.
            identifiers.extend(unsafe { cf::string_value(name) });
        }
        Ok(identifiers)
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
            PasteboardType::Identifier(identifier) => cf::string(identifier).map(Self::Made),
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
    fn every_type_written_at_once_is_listed_and_reads_back() {
        let pieces = [
            (PasteboardType::Text, &b"text"[..]),
            (PasteboardType::Identifier("public.png"), &[0x89, b'P'][..]),
        ];
        write_pasteboard_types(&pieces).unwrap();
        let types = pasteboard_types().unwrap();
        assert!(types.iter().any(|name| name == "public.png"), "{types:?}");
        let png = read_pasteboard(PasteboardType::Identifier("public.png")).unwrap();
        assert_eq!(png.as_deref(), Some(&[0x89, b'P'][..]));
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
