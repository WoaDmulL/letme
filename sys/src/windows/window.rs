//! The top-level windows: the list, what each shows, and bringing one to the front.

use std::ffi::{OsString, c_void};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::path::PathBuf;
use std::ptr;

use super::input::{self, Direction, Stroke};
use super::{Hwnd, failed, wide};

// WinUser.h
const GWL_EXSTYLE: i32 = -20;
const WS_EX_TOOLWINDOW: i32 = 0x0000_0080;
const SW_RESTORE: i32 = 9;
const HWND_MESSAGE: Hwnd = -3;
// dwmapi.h
const DWMWA_CLOAKED: u32 = 14;
// winnt.h
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
// winerror.h
const ERROR_INSUFFICIENT_BUFFER: i32 = 122;

/// The size of a `DWORD`, for the calls that take one by address.
const DWORD_SIZE: u32 = 4;
/// Window titles longer than this many UTF-16 units are cut.
const TITLE_LIMIT: usize = 1 << 15;
/// The longest path Windows has.
const PATH_LIMIT: usize = 1 << 15;

/// The left Alt key: `VK_MENU` with its scan code.
const ALT: Stroke = Stroke::Virtual {
    code: 0x12,
    scan: 0x38,
    extended: false,
};

/// `WNDENUMPROC`. Its `LPARAM` is a pointer here, which has the same size.
type EnumProc = unsafe extern "system" fn(Hwnd, *mut c_void) -> i32;

// WinUser.h
#[link(name = "user32")]
unsafe extern "system" {
    fn EnumWindows(callback: EnumProc, list: *mut c_void) -> i32;
    safe fn GetForegroundWindow() -> Hwnd;
    safe fn SetForegroundWindow(window: Hwnd) -> i32;
    safe fn IsWindowVisible(window: Hwnd) -> i32;
    safe fn IsIconic(window: Hwnd) -> i32;
    safe fn ShowWindowAsync(window: Hwnd, command: i32) -> i32;
    safe fn GetWindowLongW(window: Hwnd, index: i32) -> i32;
    fn GetWindowTextW(window: Hwnd, text: *mut u16, capacity: i32) -> i32;
    fn GetWindowThreadProcessId(window: Hwnd, process: *mut u32) -> u32;
    fn CreateWindowExW(
        extended_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Hwnd,
        menu: isize,
        instance: isize,
        param: *mut c_void,
    ) -> Hwnd;
    safe fn DestroyWindow(window: Hwnd) -> i32;
}

// dwmapi.h
#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmGetWindowAttribute(window: Hwnd, attribute: u32, value: *mut c_void, size: u32) -> i32;
}

// processthreadsapi.h, WinBase.h
#[link(name = "kernel32")]
unsafe extern "system" {
    safe fn OpenProcess(access: u32, inherit: i32, process: u32) -> RawHandle;
    fn QueryFullProcessImageNameW(
        process: RawHandle,
        flags: u32,
        name: *mut u16,
        size: *mut u32,
    ) -> i32;
}

/// A window (`HWND`). A window that closed stays a valid id: calls on it fail or find nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub(super) Hwnd);

/// The top-level windows, from the front one to the back one.
pub fn top_level_windows() -> io::Result<Vec<WindowId>> {
    let mut list = WindowList::default();
    // SAFETY: `collect` runs only during the call, each time with the pointer to `list`, which
    // outlives the call and is not touched meanwhile.
    let listed = unsafe { EnumWindows(collect, (&raw mut list).cast()) };
    if list.full {
        return Err(io::ErrorKind::OutOfMemory.into());
    }
    if listed == 0 {
        return Err(failed("EnumWindows"));
    }
    Ok(list.windows)
}

/// The window that gets the keys: `None` while none has the focus, as when it is switching.
#[must_use]
pub fn foreground_window() -> Option<WindowId> {
    let window = GetForegroundWindow();
    (window != 0).then_some(WindowId(window))
}

/// The full path of the program that process `pid` runs.
pub fn process_image(pid: u32) -> io::Result<PathBuf> {
    let process = open_process(pid)?;
    let mut buffer = vec![0; 512];
    loop {
        let mut size = u32::try_from(buffer.len()).unwrap_or(u32::MAX);
        // SAFETY: `process` has query access; `buffer` has room for `size` units, and the call
        // writes the path and its length in units, without the NUL, to `size`.
        let named = unsafe {
            QueryFullProcessImageNameW(
                process.as_raw_handle(),
                0,
                buffer.as_mut_ptr(),
                &raw mut size,
            )
        };
        if named != 0 {
            buffer.truncate(usize::try_from(size).unwrap_or(0));
            return Ok(PathBuf::from(OsString::from_wide(&buffer)));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER) || buffer.len() >= PATH_LIMIT {
            return Err(error);
        }
        buffer.resize(buffer.len().saturating_mul(2), 0);
    }
}

impl WindowId {
    #[must_use]
    pub fn is_visible(self) -> bool {
        IsWindowVisible(self.0) != 0
    }

    /// Whether the desktop window manager hides the window although it is visible: it is on
    /// another virtual desktop, or a store app's window that is not running.
    #[must_use]
    pub fn is_cloaked(self) -> bool {
        let mut cloaked: u32 = 0;
        // SAFETY: `cloaked` is the `DWORD` this attribute writes, and the size says so.
        let result = unsafe {
            DwmGetWindowAttribute(self.0, DWMWA_CLOAKED, (&raw mut cloaked).cast(), DWORD_SIZE)
        };
        result == 0 && cloaked != 0
    }

    /// Tool windows, such as floating palettes, stay out of the taskbar and Alt+Tab.
    #[must_use]
    pub fn is_tool_window(self) -> bool {
        GetWindowLongW(self.0, GWL_EXSTYLE) & WS_EX_TOOLWINDOW != 0
    }

    /// Empty when the window has no title or closed. For another process's window, Windows reads
    /// the title it keeps instead of asking the window, so a hung app does not block the call.
    #[must_use]
    pub fn title(self) -> String {
        let mut buffer = vec![0; 256];
        loop {
            let capacity = i32::try_from(buffer.len()).unwrap_or(i32::MAX);
            // SAFETY: `buffer` has room for `capacity` units, NUL included, and the call writes
            // at most that many.
            let copied = unsafe { GetWindowTextW(self.0, buffer.as_mut_ptr(), capacity) };
            let copied = usize::try_from(copied).unwrap_or(0);
            if copied.saturating_add(1) < buffer.len() || buffer.len() >= TITLE_LIMIT {
                buffer.truncate(copied);
                return String::from_utf16_lossy(&buffer);
            }
            buffer.resize(buffer.len().saturating_mul(2), 0);
        }
    }

    /// The process that made the window; `None` when it closed.
    #[must_use]
    pub fn process(self) -> Option<u32> {
        let mut pid = 0;
        // SAFETY: `pid` is the `DWORD` the call writes.
        let thread = unsafe { GetWindowThreadProcessId(self.0, &raw mut pid) };
        (thread != 0).then_some(pid)
    }

    pub(super) fn thread(self) -> u32 {
        // SAFETY: a null process pointer asks for the thread alone.
        unsafe { GetWindowThreadProcessId(self.0, ptr::null_mut()) }
    }

    /// Restores the window when it is minimized, and asks Windows to make it the foreground
    /// window. Windows grants that only to the process that sent the last input, so the request
    /// goes while this process holds Alt down. The release reaches the new foreground window,
    /// which never saw the press, so no menu bar opens.
    pub fn activate(self) -> io::Result<()> {
        input::send_keys(&[(ALT, Direction::Press)])?;
        if IsIconic(self.0) != 0 {
            ShowWindowAsync(self.0, SW_RESTORE);
        }
        SetForegroundWindow(self.0);
        input::send_keys(&[(ALT, Direction::Release)])
    }
}

/// A window this thread made, of the `STATIC` class Windows defines, destroyed on drop.
#[derive(Debug)]
pub(super) struct OwnedWindow(WindowId);

impl OwnedWindow {
    /// A window that only receives messages: it is never shown or listed.
    pub(super) fn message_only() -> io::Result<Self> {
        Self::new(None, 0, HWND_MESSAGE)
    }

    pub(super) fn new(title: Option<&str>, style: u32, parent: Hwnd) -> io::Result<Self> {
        let class = wide("STATIC")?;
        let title = title.map(wide).transpose()?;
        let title = title.as_ref().map_or(ptr::null(), Vec::as_ptr);
        // SAFETY: `class` names a class Windows defines and `title` is null or NUL-terminated,
        // both live until the call returns; the window needs no menu, instance or creation data.
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title,
                style,
                0,
                0,
                200,
                100,
                parent,
                0,
                0,
                ptr::null_mut(),
            )
        };
        if window == 0 {
            return Err(failed("CreateWindowExW"));
        }
        Ok(Self(WindowId(window)))
    }

    pub(super) fn id(&self) -> WindowId {
        self.0
    }
}

impl Drop for OwnedWindow {
    fn drop(&mut self) {
        DestroyWindow(self.0.0);
    }
}

pub(super) fn open_process(pid: u32) -> io::Result<OwnedHandle> {
    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if process.is_null() {
        return Err(failed("OpenProcess"));
    }
    // SAFETY: `OpenProcess` made the handle for this call alone.
    Ok(unsafe { OwnedHandle::from_raw_handle(process) })
}

#[derive(Default)]
struct WindowList {
    windows: Vec<WindowId>,
    /// The list could not grow, and the enumeration stopped.
    full: bool,
}

/// Adds each window to the `WindowList` at `list`. A panic must not cross into Windows, so the
/// list grows by `try_reserve`.
unsafe extern "system" fn collect(window: Hwnd, list: *mut c_void) -> i32 {
    // SAFETY: `top_level_windows` passes a pointer to its `WindowList`, which outlives the
    // enumeration, and nothing else uses it meanwhile.
    let list = unsafe { &mut *list.cast::<WindowList>() };
    if list.windows.try_reserve(1).is_err() {
        list.full = true;
        return 0;
    }
    list.windows.push(WindowId(window));
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    // WinUser.h
    const WS_VISIBLE: u32 = 0x1000_0000;
    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;

    fn shown(title: &str) -> OwnedWindow {
        OwnedWindow::new(Some(title), WS_VISIBLE | WS_OVERLAPPEDWINDOW, 0).unwrap()
    }

    #[test]
    #[ignore = "needs a desktop: shows a window"]
    fn a_shown_window_is_listed_with_its_title_and_process() {
        let window = shown("letme: a listed window");
        assert!(top_level_windows().unwrap().contains(&window.id()));
        assert!(window.id().is_visible());
        assert!(!window.id().is_tool_window());
        assert_eq!(window.id().title(), "letme: a listed window");
        assert_eq!(window.id().process(), Some(std::process::id()));
        let image = process_image(std::process::id()).unwrap();
        assert_eq!(image, std::env::current_exe().unwrap());
    }

    #[test]
    #[ignore = "needs a desktop: shows windows and activates one"]
    fn an_activated_window_becomes_the_foreground_window() {
        let first = shown("letme: first");
        let second = shown("letme: second");
        first.id().activate().unwrap();
        assert_eq!(foreground_window(), Some(first.id()));
        second.id().activate().unwrap();
        assert_eq!(foreground_window(), Some(second.id()));
    }

    #[test]
    fn a_message_only_window_is_not_listed() {
        let window = OwnedWindow::message_only().unwrap();
        assert!(!top_level_windows().unwrap().contains(&window.id()));
    }

    #[test]
    fn a_window_id_that_names_no_window_finds_nothing() {
        let none = WindowId(0x7FFF_FFF0);
        assert!(!none.is_visible());
        assert_eq!(none.title(), "");
        assert_eq!(none.process(), None);
    }
}
