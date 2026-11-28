//! The clipboard: open it, list its formats, and copy each format in or out of a memory block.

use std::ffi::c_void;
use std::io;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::{ptr, slice};

use super::window::OwnedWindow;
use super::{Hwnd, failed, wide};

// WinUser.h
const CF_TEXT: u32 = 1;
const CF_OEMTEXT: u32 = 7;
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_DIBV5: u32 = 17;
// WinBase.h
const GMEM_MOVEABLE: u32 = 0x0002;

/// Registered formats are numbered from here up.
const REGISTERED_FIRST: u32 = 0xC000;
/// Room for a registered format's name, NUL included: names are atoms of up to 255 characters.
const NAME_UNITS: usize = 256;

/// The standard formats whose data is a memory block, by the names of their constants
/// (`WinUser.h`). The others are a bitmap, a palette or a metafile (`CF_BITMAP`, `CF_PALETTE`,
/// `CF_ENHMETAFILE`, `CF_METAFILEPICT` and their `CF_DSP…` forms), a handle only their owner can
/// read (`CF_OWNERDISPLAY`, the private and GDI object ranges), or not defined.
const MEMORY_FORMATS: [(u32, &str); 14] = [
    (CF_TEXT, "CF_TEXT"),
    (4, "CF_SYLK"),
    (5, "CF_DIF"),
    (6, "CF_TIFF"),
    (CF_OEMTEXT, "CF_OEMTEXT"),
    (CF_DIB, "CF_DIB"),
    (10, "CF_PENDATA"),
    (11, "CF_RIFF"),
    (12, "CF_WAVE"),
    (CF_UNICODETEXT, "CF_UNICODETEXT"),
    (15, "CF_HDROP"),
    (16, "CF_LOCALE"),
    (CF_DIBV5, "CF_DIBV5"),
    (0x81, "CF_DSPTEXT"),
];

/// The standard formats Windows converts into one another ("Synthesized Clipboard Formats"). It
/// lists a format it can convert right after the one it converts it from.
const CONVERTIBLE: [&[u32]; 2] = [&[CF_UNICODETEXT, CF_TEXT, CF_OEMTEXT], &[CF_DIB, CF_DIBV5]];

// WinUser.h
#[link(name = "user32")]
unsafe extern "system" {
    #[link_name = "OpenClipboard"]
    safe fn open_clipboard(owner: Hwnd) -> i32;
    safe fn CloseClipboard() -> i32;
    safe fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, data: *mut c_void) -> *mut c_void;
    safe fn GetClipboardData(format: u32) -> *mut c_void;
    safe fn EnumClipboardFormats(format: u32) -> u32;
    fn RegisterClipboardFormatW(name: *const u16) -> u32;
    fn GetClipboardFormatNameW(format: u32, name: *mut u16, capacity: i32) -> i32;
}

// WinBase.h, errhandlingapi.h
#[link(name = "kernel32")]
unsafe extern "system" {
    safe fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    fn GlobalFree(memory: *mut c_void) -> *mut c_void;
    fn GlobalLock(memory: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(memory: *mut c_void) -> i32;
    fn GlobalSize(memory: *mut c_void) -> usize;
    safe fn SetLastError(code: u32);
}

/// The clipboard, open for this thread until dropped. One window at a time can have it open, so
/// other programs wait while this lives: keep it short.
#[derive(Debug)]
pub struct OpenClipboard {
    /// A message-only window, which owns the clipboard while it is open: `SetClipboardData` needs
    /// an owner window. Nothing answers its messages, so it goes when the clipboard closes.
    _owner: OwnedWindow,
    /// The thread that opened the clipboard must close it.
    _thread: PhantomData<*const ()>,
}

impl OpenClipboard {
    /// Opens the clipboard. While another program has it open, calls `wait`, then tries again,
    /// until `wait` returns `false`.
    pub fn new(mut wait: impl FnMut() -> bool) -> io::Result<Self> {
        let owner = OwnedWindow::message_only()?;
        while open_clipboard(owner.id().0) == 0 {
            let error = failed("OpenClipboard");
            if !wait() {
                return Err(error);
            }
        }
        Ok(Self {
            _owner: owner,
            _thread: PhantomData,
        })
    }

    /// Empties the clipboard and makes this its owner, which [`OpenClipboard::set`] needs.
    pub fn empty(&mut self) -> io::Result<()> {
        if EmptyClipboard() == 0 {
            return Err(failed("EmptyClipboard"));
        }
        Ok(())
    }

    /// Adds `data`, whose memory block the clipboard then owns.
    pub fn set(&mut self, data: ClipboardData) -> io::Result<()> {
        // SAFETY: this thread has the clipboard open, and the format's data is a memory block,
        // which `data.block` is. The clipboard takes the block over when the call succeeds.
        let stored = unsafe { SetClipboardData(data.format, data.block.0) };
        if stored.is_null() {
            return Err(failed("SetClipboardData"));
        }
        data.block.hand_over();
        Ok(())
    }

    /// The data of `format`. `None` when the clipboard lacks it, or keeps it in something other
    /// than a memory block (a bitmap, a metafile).
    pub fn get(&self, format: u32) -> io::Result<Option<Vec<u8>>> {
        if !holds_memory(format) {
            return Ok(None);
        }
        let block = GetClipboardData(format);
        if block.is_null() {
            return Ok(None);
        }
        // SAFETY: `block` is the clipboard's memory block for this format, valid while this
        // thread keeps the clipboard open.
        let size = unsafe { GlobalSize(block) };
        if size == 0 {
            return Ok(Some(Vec::new()));
        }
        // SAFETY: as above.
        let bytes = unsafe { GlobalLock(block) };
        if bytes.is_null() {
            return Err(failed("GlobalLock"));
        }
        // SAFETY: the locked block holds `size` bytes, which stay in place until it is unlocked.
        let data = unsafe { slice::from_raw_parts(bytes.cast::<u8>(), size) }.to_vec();
        // SAFETY: this is the lock taken above.
        unsafe { GlobalUnlock(block) };
        Ok(Some(data))
    }

    /// `CF_UNICODETEXT` up to its NUL. Windows makes it from `CF_TEXT` or `CF_OEMTEXT` when the
    /// clipboard holds only those.
    pub fn text(&self) -> io::Result<Option<String>> {
        Ok(self.get(CF_UNICODETEXT)?.map(|bytes| text_from(&bytes)))
    }

    /// The formats the clipboard holds, in the order the owner added them, without those Windows
    /// converts from one listed before them: it converts them again from that one.
    pub fn formats(&self) -> io::Result<Vec<u32>> {
        let mut formats = Vec::new();
        SetLastError(0);
        let mut format = EnumClipboardFormats(0);
        while format != 0 {
            formats.push(format);
            format = EnumClipboardFormats(format);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(0) {
            return Err(error);
        }
        Ok(without_conversions(formats))
    }
}

impl Drop for OpenClipboard {
    fn drop(&mut self) {
        CloseClipboard();
    }
}

/// Data for one format, checked and copied into a movable memory block before the clipboard opens,
/// so that data the clipboard cannot keep is refused before [`OpenClipboard::empty`] clears it.
#[derive(Debug)]
pub struct ClipboardData {
    format: u32,
    block: Block,
}

impl ClipboardData {
    /// Refuses empty data, which Windows cannot put in a memory block, and a format whose data is
    /// not a memory block.
    pub fn new(format: u32, data: &[u8]) -> io::Result<Self> {
        if !holds_memory(format) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the clipboard keeps this format in something other than a memory block",
            ));
        }
        if data.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the clipboard keeps no empty data",
            ));
        }
        Ok(Self {
            format,
            block: Block::copy_of(data)?,
        })
    }

    /// `text` as `CF_UNICODETEXT`. Windows text ends at a NUL, so text that holds one is refused.
    pub fn text(text: &str) -> io::Result<Self> {
        let bytes: Vec<u8> = wide(text)?.into_iter().flat_map(u16::to_le_bytes).collect();
        Self::new(CF_UNICODETEXT, &bytes)
    }
}

/// The format [`format_name`] gives the name of: a standard format by the name of its constant
/// (`CF_DIB`), any other name as a registered format (`RegisterClipboardFormatW`), which every
/// program gets for the same name. Registered names ignore case.
pub fn format_named(name: &str) -> io::Result<u32> {
    if let Some(&(format, _)) = MEMORY_FORMATS.iter().find(|&&(_, known)| known == name) {
        return Ok(format);
    }
    let name = wide(name)?;
    // SAFETY: `name` is NUL-terminated and lives until the call returns.
    let format = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if format == 0 {
        return Err(failed("RegisterClipboardFormatW"));
    }
    Ok(format)
}

/// The name [`format_named`] takes back. `None` for a format whose data is not a memory block,
/// and for a registered format named like a standard one.
#[must_use]
pub fn format_name(format: u32) -> Option<String> {
    if let Some(&(_, name)) = MEMORY_FORMATS.iter().find(|&&(known, _)| known == format) {
        return Some(name.to_owned());
    }
    if format < REGISTERED_FIRST {
        return None;
    }
    let mut name = [0_u16; NAME_UNITS];
    let capacity = i32::try_from(name.len()).ok()?;
    // SAFETY: `name` has room for `capacity` units, NUL included, which the call writes at most.
    let length = unsafe { GetClipboardFormatNameW(format, name.as_mut_ptr(), capacity) };
    let name = String::from_utf16_lossy(name.get(..usize::try_from(length).ok()?)?);
    let standard = MEMORY_FORMATS.iter().any(|&(_, known)| known == name);
    (!name.is_empty() && !standard).then_some(name)
}

fn holds_memory(format: u32) -> bool {
    format >= REGISTERED_FIRST || MEMORY_FORMATS.iter().any(|&(known, _)| known == format)
}

fn without_conversions(formats: Vec<u32>) -> Vec<u32> {
    let mut kept: Vec<u32> = Vec::with_capacity(formats.len());
    for format in formats {
        let group = CONVERTIBLE.iter().find(|group| group.contains(&format));
        let converted =
            group.is_some_and(|group| kept.iter().any(|earlier| group.contains(earlier)));
        if !converted {
            kept.push(format);
        }
    }
    kept
}

/// The text in `bytes`, UTF-16 up to the first NUL. An unpaired surrogate becomes U+FFFD.
fn text_from(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let Ok(pair) = <[u8; 2]>::try_from(pair) else {
            break;
        };
        let unit = u16::from_le_bytes(pair);
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

/// A movable global memory block, freed on drop unless the clipboard took it.
#[derive(Debug)]
struct Block(*mut c_void);

impl Block {
    fn copy_of(data: &[u8]) -> io::Result<Self> {
        let block = GlobalAlloc(GMEM_MOVEABLE, data.len());
        if block.is_null() {
            return Err(failed("GlobalAlloc"));
        }
        let block = Self(block);
        // SAFETY: `block` is a live movable block; the lock gives the address of its bytes.
        let bytes = unsafe { GlobalLock(block.0) };
        if bytes.is_null() {
            return Err(failed("GlobalLock"));
        }
        // SAFETY: the locked block holds `data.len()` bytes, which do not overlap `data`.
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), bytes.cast::<u8>(), data.len()) };
        // SAFETY: this is the lock taken above.
        unsafe { GlobalUnlock(block.0) };
        Ok(block)
    }

    fn hand_over(self) {
        let _owned_by_the_clipboard = ManuallyDrop::new(self);
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: `GlobalAlloc` made the block, and the clipboard did not take it.
        unsafe { GlobalFree(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_ends_at_its_nul_and_keeps_surrogate_pairs() {
        let bytes: Vec<u8> = [0x68, 0xD83C, 0xDF89, 0, 0x78]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(text_from(&bytes), "h🎉");
        assert_eq!(text_from(&[0x61, 0, 0x62]), "a");
        assert_eq!(text_from(&0xD800_u16.to_le_bytes()), "\u{FFFD}");
    }

    #[test]
    fn a_standard_format_goes_by_its_constant_and_comes_back_by_it() {
        assert_eq!(
            format_name(CF_UNICODETEXT).as_deref(),
            Some("CF_UNICODETEXT")
        );
        assert_eq!(format_named("CF_DIB").unwrap(), 8);
        assert_eq!(format_named("CF_UNICODETEXT").unwrap(), CF_UNICODETEXT);
    }

    #[test]
    fn a_format_kept_as_a_handle_has_no_name() {
        let bitmap = 2;
        let enhanced_metafile = 14;
        let private = 0x0200;
        for format in [bitmap, enhanced_metafile, private] {
            assert_eq!(format_name(format), None, "{format}");
            assert!(!holds_memory(format), "{format}");
        }
    }

    #[test]
    fn a_registered_name_comes_back_as_it_was_registered() {
        let format = format_named("PNG").unwrap();
        assert!(format >= REGISTERED_FIRST);
        assert_eq!(format_named("png").unwrap(), format);
        assert_eq!(format_name(format).as_deref(), Some("PNG"));
    }

    #[test]
    fn empty_data_a_handle_format_and_text_with_a_nul_are_refused_before_the_clipboard_opens() {
        let png = format_named("PNG").unwrap();
        let bitmap = 2;
        let refused = [
            ClipboardData::new(png, &[]),
            ClipboardData::new(bitmap, b"BM"),
            ClipboardData::text("a\0b"),
        ];
        for data in refused {
            let error = data.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{error}");
        }
    }

    #[test]
    fn a_format_windows_converts_from_one_listed_before_it_is_left_out() {
        let png = format_named("PNG").unwrap();
        let locale = 16;
        let bitmap = 2;
        let text = vec![png, CF_UNICODETEXT, locale, CF_TEXT, CF_OEMTEXT];
        assert_eq!(without_conversions(text), [png, CF_UNICODETEXT, locale]);
        let ansi_first = vec![CF_TEXT, CF_OEMTEXT, CF_UNICODETEXT];
        assert_eq!(without_conversions(ansi_first), [CF_TEXT]);
        let image = vec![CF_DIBV5, bitmap, CF_DIB];
        assert_eq!(without_conversions(image), [CF_DIBV5, bitmap]);
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn what_is_written_reads_back() {
        let mut clipboard = OpenClipboard::new(|| false).unwrap();
        clipboard.empty().unwrap();
        let text = ClipboardData::text("héllo 🎉").unwrap();
        clipboard.set(text).unwrap();
        assert_eq!(clipboard.text().unwrap().as_deref(), Some("héllo 🎉"));
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn bytes_round_trip_whole_with_their_nuls_in_the_order_written() {
        let png = format_named("PNG").unwrap();
        let html = format_named("text/html").unwrap();
        let bytes = [0x89, b'P', b'N', b'G', 0, 0, 0xFF];
        let mut clipboard = OpenClipboard::new(|| false).unwrap();
        clipboard.empty().unwrap();
        for (format, data) in [(png, &bytes[..]), (html, b"<b>")] {
            clipboard
                .set(ClipboardData::new(format, data).unwrap())
                .unwrap();
        }
        assert_eq!(clipboard.get(png).unwrap().as_deref(), Some(&bytes[..]));
        assert_eq!(clipboard.get(html).unwrap().as_deref(), Some(&b"<b>"[..]));
        let formats = clipboard.formats().unwrap();
        assert!(formats.starts_with(&[png, html]), "{formats:?}");
    }

    #[test]
    #[ignore = "needs a desktop: replaces the clipboard"]
    fn a_format_that_was_not_written_reads_as_none() {
        let mut clipboard = OpenClipboard::new(|| false).unwrap();
        clipboard.empty().unwrap();
        let text = ClipboardData::text("text only").unwrap();
        clipboard.set(text).unwrap();
        let png = format_named("PNG").unwrap();
        assert_eq!(clipboard.get(png).unwrap(), None);
    }

    #[test]
    #[ignore = "needs a desktop: opens the clipboard"]
    fn a_second_open_waits_and_tries_again_until_told_to_stop() {
        let _first = OpenClipboard::new(|| false).unwrap();
        let second = std::thread::spawn(|| {
            let mut waits = 0;
            let opened = OpenClipboard::new(|| {
                waits += 1;
                waits < 3
            });
            (opened.map(drop), waits)
        });
        let (opened, waits) = second.join().unwrap();
        assert!(opened.is_err());
        assert_eq!(waits, 3);
    }
}
