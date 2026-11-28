//! The keyboard layout the user selected, which turns keys into the characters apps read.

use std::sync::{Mutex, PoisonError};

use super::Object;
use super::cf::{self, Owned};

/// `kUCKeyActionDown`.
const KEY_DOWN: u16 = 0;
/// `kUCKeyTranslateNoDeadKeysMask`: no key starts a dead-key state.
const NO_DEAD_KEYS: u32 = 1;

// Carbon's modifiers (`Events.h`). Their bits 8 to 15 are the modifier state `UCKeyTranslate`
// reads.
const CMD_KEY: u32 = 1 << 8;
const SHIFT_KEY: u32 = 1 << 9;
const ALPHA_LOCK: u32 = 1 << 10;
const OPTION_KEY: u32 = 1 << 11;
const CONTROL_KEY: u32 = 1 << 12;

/// Each modifier's `CGEventFlags`, with its Carbon modifier.
const MODIFIERS: [(u64, u32); 5] = [
    (0x0010_0000, CMD_KEY),
    (0x0002_0000, SHIFT_KEY),
    (0x0001_0000, ALPHA_LOCK),
    (0x0008_0000, OPTION_KEY),
    (0x0004_0000, CONTROL_KEY),
];

// TextInputSources.h and Events.h in HIToolbox, which a program links through its umbrella
// framework, Carbon
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn TISCopyCurrentKeyboardLayoutInputSource() -> Object;
    fn TISGetInputSourceProperty(source: Object, key: Object) -> Object;
    safe static kTISPropertyUnicodeKeyLayoutData: Object;
    fn LMGetKbdType() -> u8;
}

// UnicodeUtilities.h in CarbonCore
#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn UCKeyTranslate(
        layout: *const u8,
        keycode: u16,
        action: u16,
        modifier_state: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        capacity: usize,
        length: *mut usize,
        units: *mut u16,
    ) -> i32;
}

// pthread.h
unsafe extern "C" {
    safe fn pthread_main_np() -> i32;
}

// NSApplication.h: nil until the program makes its application object.
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    static mut NSApp: Object;
}

/// Held while `letme` calls `TextInputSources`: outside an app, Apple's docs allow any thread,
/// one at a time.
static TEXT_INPUT_SOURCES: Mutex<()> = Mutex::new(());

/// A keyboard layout: its `uchr` data, and the type of the keyboard it reads keys from.
#[derive(Debug)]
pub struct Layout {
    data: Owned,
    keyboard_type: u32,
}

impl Layout {
    /// The layout of the selected input source; for an input method, the layout it types with.
    /// `None` when that has no Unicode data, and in an app off the main thread: Apple's docs
    /// allow `TextInputSources` only on an app's main thread.
    #[must_use]
    pub fn current() -> Option<Self> {
        if pthread_main_np() == 0 && runs_an_app() {
            return None;
        }
        let _only_caller = TEXT_INPUT_SOURCES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // SAFETY: on an app's main thread, or outside an app with the lock held.
        unsafe { Self::read() }
    }

    /// The character `keycode` types with the modifiers of `flags` held, as
    /// [`post_key`](super::post_key) takes them. `None` when it types none, or more than one.
    #[must_use]
    pub fn character(&self, keycode: u16, flags: u64) -> Option<char> {
        // SAFETY: `data` is a live object.
        let layout = unsafe { cf::data_bytes(self.data.as_object()) }?;
        let mut dead_key_state = 0;
        let mut units = [0; 4];
        let mut length = 0;
        // SAFETY: `layout` is `uchr` data, which `data` keeps alive; `units` has room for
        // `units.len()` UTF-16 units, and `length` receives their count.
        let status = unsafe {
            UCKeyTranslate(
                layout,
                keycode,
                KEY_DOWN,
                modifier_state(flags),
                self.keyboard_type,
                NO_DEAD_KEYS,
                &raw mut dead_key_state,
                units.len(),
                &raw mut length,
                units.as_mut_ptr(),
            )
        };
        if status != 0 {
            return None;
        }
        one_character(units.get(..length)?)
    }

    /// # Safety
    ///
    /// No other thread calls `TextInputSources` until this returns.
    unsafe fn read() -> Option<Self> {
        // SAFETY: the caller promises that no other thread calls TextInputSources.
        let source = unsafe { TISCopyCurrentKeyboardLayoutInputSource() };
        // SAFETY: a Copy function hands over the reference it returns.
        let source = unsafe { Owned::new(source) }?;
        let key = kTISPropertyUnicodeKeyLayoutData;
        // SAFETY: as above; `source` is a live input source, and `key` the constant TIS defines.
        let data = unsafe { TISGetInputSourceProperty(source.as_object(), key) };
        // SAFETY: `data` is null or a live object, which `source` keeps alive until this returns.
        let data = unsafe { Owned::retain(data) }?;
        // SAFETY: `data` is a live object.
        if !unsafe { cf::has_type(data.as_object(), cf::CFDataGetTypeID()) } {
            return None;
        }
        // SAFETY: the caller promises that no other thread calls TextInputSources.
        let keyboard_type = unsafe { LMGetKbdType() };
        Some(Self {
            data,
            keyboard_type: u32::from(keyboard_type),
        })
    }
}

fn runs_an_app() -> bool {
    let app = &raw const NSApp;
    // SAFETY: AppKit writes `NSApp` once, when the program makes its application object.
    !unsafe { app.read() }.is_null()
}

/// The modifier state `UCKeyTranslate` reads for `flags`: Carbon's modifiers, shifted right by 8.
fn modifier_state(flags: u64) -> u32 {
    let mut modifiers = 0;
    for (flag, modifier) in MODIFIERS {
        if flags & flag != 0 {
            modifiers |= modifier;
        }
    }
    (modifiers >> 8) & 0xFF
}

/// The character in the UTF-16 `units`, or `None` unless they hold exactly one.
fn one_character(units: &[u16]) -> Option<char> {
    let mut characters = char::decode_utf16(units.iter().copied());
    let first = characters.next()?.ok()?;
    characters.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    const COMMAND_FLAG: u64 = 0x0010_0000;
    const SHIFT_FLAG: u64 = 0x0002_0000;
    const SPACE: u16 = 0x31;

    #[test]
    fn command_and_shift_are_the_low_bits_of_the_carbon_modifier_state() {
        assert_eq!(modifier_state(0), 0);
        assert_eq!(modifier_state(COMMAND_FLAG), 0x01);
        assert_eq!(modifier_state(COMMAND_FLAG | SHIFT_FLAG), 0x03);
        assert_eq!(modifier_state(0x0004_0000 | 0x0008_0000), 0x18);
    }

    #[test]
    fn a_key_types_one_character_even_as_a_surrogate_pair() {
        assert_eq!(one_character(&[0x61]), Some('a'));
        assert_eq!(one_character(&[0xD83C, 0xDF89]), Some('🎉'));
        assert_eq!(one_character(&[]), None);
        assert_eq!(one_character(&[0x61, 0x62]), None);
    }

    #[test]
    fn a_test_runs_no_app() {
        assert!(!runs_an_app());
    }

    #[test]
    #[ignore = "needs a desktop: reads the selected keyboard layout"]
    fn outside_an_app_the_layout_is_read_on_any_thread() {
        let read = thread::spawn(|| Layout::current().is_some());
        assert!(read.join().unwrap());
    }

    #[test]
    #[ignore = "needs a desktop: reads the selected keyboard layout"]
    fn the_space_bar_types_a_space_on_the_selected_layout() {
        let layout = Layout::current().unwrap();
        assert_eq!(layout.character(SPACE, 0), Some(' '));
    }
}
