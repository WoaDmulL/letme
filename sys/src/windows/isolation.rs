//! What keeps input from a window: another desktop that has the input, and User Interface
//! Privilege Isolation (UIPI), which drops input sent to a process of a higher integrity level.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr;

use super::Hwnd;
use super::input::{PhysicalPixels, Point, cursor_position};
use super::window::{WindowId, open_process};

// WinUser.h
const DESKTOP_READOBJECTS: u32 = 0x0001;
const UOI_NAME: i32 = 2;
// winerror.h
const ERROR_ACCESS_DENIED: i32 = 5;
// winnt.h
const TOKEN_QUERY: u32 = 0x0008;
// `TOKEN_INFORMATION_CLASS` in winnt.h
const TOKEN_INTEGRITY_LEVEL: i32 = 25;
const TOKEN_UI_ACCESS: i32 = 26;

/// Room for a desktop name, in UTF-16 units.
const NAME_UNITS: usize = 256;
/// Room for a `TOKEN_MANDATORY_LABEL` and the SID after it, in pointer-sized words, so the label
/// is aligned.
const LABEL_WORDS: usize = 16;
/// The offset of the first sub-authority in a SID: revision, count, and a 6-byte authority.
const SID_SUB_AUTHORITIES: usize = 8;

// WinUser.h
#[link(name = "user32")]
unsafe extern "system" {
    safe fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> isize;
    safe fn GetThreadDesktop(thread: u32) -> isize;
    fn CloseDesktop(desktop: isize) -> i32;
    fn GetUserObjectInformationW(
        object: isize,
        index: i32,
        info: *mut c_void,
        length: u32,
        needed: *mut u32,
    ) -> i32;
    safe fn WindowFromPoint(point: Point) -> Hwnd;
}

// processthreadsapi.h
#[link(name = "kernel32")]
unsafe extern "system" {
    safe fn GetCurrentThreadId() -> u32;
    safe fn GetCurrentProcess() -> *mut c_void;
}

// processthreadsapi.h, securitybaseapi.h
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
    fn GetTokenInformation(
        token: *mut c_void,
        class: i32,
        info: *mut c_void,
        length: u32,
        returned: *mut u32,
    ) -> i32;
}

/// Whether Windows gives the keyboard and pointer to the desktop this thread is on. It does not
/// while the secure desktop is up (a UAC prompt, the lock screen, Ctrl+Alt+Del), and never to a
/// program on a service's desktop.
#[must_use]
pub fn input_desktop_is_ours() -> bool {
    let input = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
    if input == 0 {
        return io::Error::last_os_error().raw_os_error() != Some(ERROR_ACCESS_DENIED);
    }
    let input = Desktop(input);
    let ours = GetThreadDesktop(GetCurrentThreadId());
    if let (Some(input), Some(ours)) = (object_name(input.0), object_name(ours)) {
        input == ours
    } else {
        true
    }
}

/// Whether UIPI drops what this process sends to `window`: the window's process runs at a higher
/// integrity level, as a program run as administrator does for one that is not, and this process
/// lacks `uiAccess`. `false` when Windows does not let this process read either level: it lets a
/// program read the level of an elevated program of the same account, and refuses it for another
/// account's program, which may run at this process's level.
#[must_use]
pub fn uipi_blocks(window: WindowId) -> bool {
    let Some(theirs) = window.process().and_then(process_integrity) else {
        return false;
    };
    let Some(own) = own_token() else {
        return false;
    };
    let Some(ours) = integrity(&own) else {
        return false;
    };
    theirs > ours && !ui_access(&own)
}

/// The window under the pointer, which gets its buttons and wheel.
#[must_use]
pub fn window_under_pointer() -> Option<WindowId> {
    let (x, y) = cursor_position().ok()?;
    let _pixels = PhysicalPixels::new();
    let window = WindowFromPoint(Point { x, y });
    (window != 0).then_some(WindowId(window))
}

/// A desktop handle from `OpenInputDesktop`, closed on drop.
struct Desktop(isize);

impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: `OpenInputDesktop` made the handle for this guard alone, which closes it once.
        unsafe { CloseDesktop(self.0) };
    }
}

fn object_name(object: isize) -> Option<Vec<u16>> {
    let mut name = [0_u16; NAME_UNITS];
    let bytes = u32::try_from(size_of_val(&name)).ok()?;
    let mut needed = 0;
    // SAFETY: `name` has room for `bytes` bytes, which the call writes at most; `needed` is the
    // `DWORD` it writes the size it needs to.
    let read = unsafe {
        GetUserObjectInformationW(
            object,
            UOI_NAME,
            name.as_mut_ptr().cast(),
            bytes,
            &raw mut needed,
        )
    };
    (read != 0).then(|| name.into_iter().take_while(|&unit| unit != 0).collect())
}

fn process_integrity(pid: u32) -> Option<u32> {
    let process = open_process(pid).ok()?;
    let token = token(process.as_handle())?;
    integrity(&token)
}

fn own_token() -> Option<OwnedHandle> {
    // SAFETY: the pseudo handle of the current process is valid for the whole run.
    let process = unsafe { BorrowedHandle::borrow_raw(GetCurrentProcess()) };
    token(process)
}

fn token(process: BorrowedHandle<'_>) -> Option<OwnedHandle> {
    let mut token = ptr::null_mut();
    // SAFETY: `process` is a live process handle, and `token` receives a new handle.
    let opened = unsafe { OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &raw mut token) };
    if opened == 0 {
        return None;
    }
    // SAFETY: `OpenProcessToken` made the handle for this call alone.
    Some(unsafe { OwnedHandle::from_raw_handle(token) })
}

/// The integrity level of `token`: the last sub-authority of its mandatory label's SID, 0x2000
/// for medium and 0x3000 for high.
fn integrity(token: &OwnedHandle) -> Option<u32> {
    let mut label = [0_usize; LABEL_WORDS];
    let bytes = u32::try_from(size_of_val(&label)).ok()?;
    let mut returned = 0;
    // SAFETY: `token` has query access; `label` is aligned for a `TOKEN_MANDATORY_LABEL` and has
    // room for `bytes` bytes, which the call writes at most.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TOKEN_INTEGRITY_LEVEL,
            label.as_mut_ptr().cast(),
            bytes,
            &raw mut returned,
        )
    };
    if read == 0 {
        return None;
    }
    label_level(&label)
}

/// Reads a `TOKEN_MANDATORY_LABEL` written into `label`: its first word points at the SID, which
/// Windows puts later in the same buffer.
fn label_level(label: &[usize; LABEL_WORDS]) -> Option<u32> {
    let offset = label.first()?.checked_sub(label.as_ptr().addr())?;
    let bytes: Vec<u8> = label.iter().flat_map(|word| word.to_ne_bytes()).collect();
    last_sub_authority(bytes.get(offset..)?)
}

fn last_sub_authority(sid: &[u8]) -> Option<u32> {
    let count = usize::from(*sid.get(1)?);
    let start = SID_SUB_AUTHORITIES.checked_add(count.checked_sub(1)?.checked_mul(4)?)?;
    let authority = sid.get(start..start.checked_add(4)?)?;
    Some(u32::from_ne_bytes(authority.try_into().ok()?))
}

fn ui_access(token: &OwnedHandle) -> bool {
    let mut value: u32 = 0;
    let mut returned = 0;
    // SAFETY: `token` has query access, and `value` is the `DWORD` this class writes.
    let read = unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TOKEN_UI_ACCESS,
            (&raw mut value).cast(),
            4,
            &raw mut returned,
        )
    };
    read != 0 && value != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    const HIGH: u32 = 0x3000;

    /// A `TOKEN_MANDATORY_LABEL` as Windows writes it, without its SID pointer: the attributes,
    /// then the SID `S-1-16-12288` 16 bytes in.
    fn high_label() -> [usize; LABEL_WORDS] {
        let mut label = [0_usize; LABEL_WORDS];
        let sid = [1_u8, 1, 0, 0, 0, 0, 0, 16, 0x00, 0x30, 0, 0];
        let mut bytes = vec![0_u8; 16];
        bytes.extend(sid);
        bytes.resize(size_of_val(&label), 0);
        for (word, chunk) in label.iter_mut().zip(bytes.chunks_exact(size_of::<usize>())) {
            *word = usize::from_ne_bytes(chunk.try_into().unwrap());
        }
        label
    }

    #[test]
    fn the_level_is_the_last_sub_authority_of_the_label_sid() {
        let mut label = high_label();
        label[0] = label.as_ptr().addr() + 16;
        assert_eq!(label_level(&label), Some(HIGH));
    }

    #[test]
    fn a_label_pointing_outside_its_buffer_has_no_level() {
        let mut label = high_label();
        label[0] = 8;
        assert_eq!(label_level(&label), None);
        let no_sub_authority = [1_u8, 0, 0, 0, 0, 0, 0, 16];
        assert_eq!(last_sub_authority(&no_sub_authority), None);
    }

    #[test]
    fn this_process_has_an_integrity_level_and_no_ui_access() {
        let own = own_token().unwrap();
        assert!(integrity(&own).is_some());
        assert!(!ui_access(&own));
    }

    #[test]
    #[ignore = "needs a desktop: reads the input desktop"]
    fn a_program_on_the_users_desktop_gets_the_input() {
        assert!(input_desktop_is_ours());
    }
}
