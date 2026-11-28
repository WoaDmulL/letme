//! The keyboard layout that turns keys into characters for the foreground window, and which keys
//! are down.

use super::window::{WindowId, foreground_window};

// WinUser.h
const MAPVK_VK_TO_VSC_EX: u32 = 4;

/// The shift states `VkKeyScanExW` reports that `letme` can press: Shift, Ctrl and Alt.
const SHIFT: u8 = 1;
const CONTROL: u8 = 2;
const ALT: u8 = 4;

// WinUser.h
#[link(name = "user32")]
unsafe extern "system" {
    safe fn GetKeyboardLayout(thread: u32) -> isize;
    safe fn VkKeyScanExW(character: u16, layout: isize) -> i16;
    safe fn MapVirtualKeyExW(code: u32, kind: u32, layout: isize) -> u32;
    safe fn GetAsyncKeyState(key: i32) -> i16;
}

/// A keyboard layout (`HKL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout(isize);

/// The key that types a character, with the modifiers it needs. Ctrl and Alt together are
/// `AltGr`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutKey {
    pub code: u16,
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
}

impl Layout {
    /// The layout of the thread that owns the foreground window, which turns keys into characters
    /// there. The calling thread's when no window is in the foreground.
    #[must_use]
    pub fn foreground() -> Self {
        let thread = foreground_window().map_or(0, WindowId::thread);
        Self(GetKeyboardLayout(thread))
    }

    /// `None` when no key of the layout types `character`, or only after a dead key.
    #[must_use]
    pub fn key_for(self, character: char) -> Option<LayoutKey> {
        let unit = u16::try_from(u32::from(character)).ok()?;
        layout_key(VkKeyScanExW(unit, self.0))
    }

    /// The scan code of the virtual key `code`, and whether it has the `0xE0` or `0xE1` prefix.
    /// 0 when the layout has no key for it.
    #[must_use]
    pub fn scan_code(self, code: u16) -> (u16, bool) {
        scan_code(MapVirtualKeyExW(
            u32::from(code),
            MAPVK_VK_TO_VSC_EX,
            self.0,
        ))
    }
}

/// Whether the key with the virtual key `code` is down now, on any keyboard. Keys that this
/// process sent count too.
#[must_use]
pub fn key_is_down(code: u16) -> bool {
    GetAsyncKeyState(i32::from(code)) < 0
}

/// Reads `VkKeyScanExW`: the virtual key in the low byte, the shift state in the high one, -1 for
/// none. A shift state with keys other than Shift, Ctrl and Alt (Hankaku, the reserved ones) is
/// none too.
fn layout_key(found: i16) -> Option<LayoutKey> {
    let [code, state] = found.to_le_bytes();
    if code == 0xFF || state & !(SHIFT | CONTROL | ALT) != 0 {
        return None;
    }
    Some(LayoutKey {
        code: u16::from(code),
        shift: state & SHIFT != 0,
        control: state & CONTROL != 0,
        alt: state & ALT != 0,
    })
}

fn scan_code(mapped: u32) -> (u16, bool) {
    let [code, prefix, ..] = mapped.to_le_bytes();
    (u16::from(code), prefix == 0xE0 || prefix == 0xE1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VK_A: u16 = 0x41;
    const VK_Q: u16 = 0x51;

    #[test]
    fn a_found_key_carries_the_modifiers_its_shift_state_names() {
        assert_eq!(
            layout_key(0x0141),
            Some(LayoutKey {
                code: VK_A,
                shift: true,
                control: false,
                alt: false,
            })
        );
        let alt_gr = layout_key(0x0651).unwrap();
        assert_eq!(
            (alt_gr.code, alt_gr.shift, alt_gr.control, alt_gr.alt),
            (VK_Q, false, true, true)
        );
    }

    #[test]
    fn no_key_or_a_shift_state_letme_cannot_press_is_none() {
        assert_eq!(layout_key(-1), None);
        assert_eq!(layout_key(0x0841), None);
    }

    #[test]
    fn a_prefixed_scan_code_is_an_extended_key() {
        assert_eq!(scan_code(0xE04B), (0x4B, true));
        assert_eq!(scan_code(0x001E), (0x1E, false));
    }

    #[test]
    #[ignore = "needs a desktop: reads the foreground window's keyboard layout"]
    fn the_us_layout_types_a_capital_with_shift_on_its_letter_key() {
        let layout = Layout::foreground();
        let key = layout.key_for('A').unwrap();
        assert_eq!((key.code, key.shift, key.control), (VK_A, true, false));
        assert_eq!(layout.scan_code(VK_A), (0x1E, false));
    }
}
