mod clipboard;
mod input;
mod isolation;
mod layout;
mod window;

use std::io;

pub use clipboard::{ClipboardData, OpenClipboard, format_name, format_named};
pub use input::{
    Direction, MouseButton, Stroke, Wheel, cursor_position, is_on_a_monitor, move_pointer,
    send_button, send_keys, send_wheel,
};
pub use isolation::{input_desktop_is_ours, uipi_blocks, window_under_pointer};
pub use layout::{Layout, LayoutKey, key_is_down};
pub use window::{WindowId, foreground_window, process_image, top_level_windows};

/// A window handle (`HWND`), as the number it is. Windows looks up every window handle it is
/// given, so any value is safe to pass: one that names no window makes the call fail.
type Hwnd = isize;

/// The error of the Win32 function `call`, which just failed. Some fail without setting one.
fn failed(call: &str) -> io::Error {
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(0) {
        return io::Error::other(format!("{call} failed without saying why"));
    }
    error
}

/// `text` as a wide string with its terminating NUL. A NUL inside would end the string early, so
/// it is refused.
fn wide(text: &str) -> io::Result<Vec<u16>> {
    if text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Windows strings end at a NUL, and this one holds one",
        ));
    }
    Ok(text.encode_utf16().chain([0]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wide_string_ends_in_one_nul_and_refuses_another_inside() {
        assert_eq!(wide("PNG").unwrap(), [0x50, 0x4E, 0x47, 0]);
        assert_eq!(wide("🎉").unwrap(), [0xD83C, 0xDF89, 0]);
        let error = wide("a\0b").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
