//! Accessibility: whether this process may control others, and the windows of other apps.

use std::io;
use std::ptr;

use super::Object;
use super::cf::{self, Owned};

/// `kAXErrorSuccess`.
const SUCCESS: i32 = 0;

// AXUIElement.h in HIServices
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    safe fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: Object) -> u8;
    safe static kAXTrustedCheckOptionPrompt: Object;
    safe fn AXUIElementCreateSystemWide() -> Object;
    safe fn AXUIElementCreateApplication(pid: i32) -> Object;
    safe fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCopyAttributeValue(element: Object, attribute: Object, value: *mut Object)
    -> i32;
    fn AXUIElementSetAttributeValue(element: Object, attribute: Object, value: Object) -> i32;
    fn AXUIElementPerformAction(element: Object, action: Object) -> i32;
    fn AXUIElementGetPid(element: Object, pid: *mut i32) -> i32;
}

// CarbonEventsCore.h in HIToolbox, which a program links through its umbrella framework, Carbon
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    safe fn IsSecureEventInputEnabled() -> u8;
}

/// Whether the user allowed this process (for a command, the terminal app that runs it) to
/// control the computer, in System Settings, Privacy & Security, Accessibility.
#[must_use]
pub fn is_trusted() -> bool {
    AXIsProcessTrusted() != 0
}

/// Like [`is_trusted`]; when the permission is missing, macOS also shows the dialog that leads
/// the user to the setting.
#[must_use]
pub fn ask_for_trust() -> bool {
    // SAFETY: the key is the constant Accessibility defines, and the value a constant boolean.
    let Ok(options) = (unsafe { cf::dictionary(kAXTrustedCheckOptionPrompt, cf::kCFBooleanTrue) })
    else {
        return is_trusted();
    };
    // SAFETY: `options` is a live dictionary.
    unsafe { AXIsProcessTrustedWithOptions(options.as_object()) != 0 }
}

/// Whether an app turned Secure Input on, as password fields and terminals with Secure Keyboard
/// Entry do.
#[must_use]
pub fn secure_input_enabled() -> bool {
    IsSecureEventInputEnabled() != 0
}

#[must_use]
pub fn focused_app() -> Option<i32> {
    // SAFETY: a Create function hands over the reference it returns.
    let system = unsafe { Owned::new(AXUIElementCreateSystemWide()) }?;
    // SAFETY: `system` is an accessibility element.
    let app = unsafe { attribute(system.as_object(), "AXFocusedApplication") }?;
    // SAFETY: `app` is a live object.
    if !unsafe { cf::has_type(app.as_object(), AXUIElementGetTypeID()) } {
        return None;
    }
    let mut pid = 0;
    // SAFETY: `app` is an accessibility element, and `pid` receives its process.
    let error = unsafe { AXUIElementGetPid(app.as_object(), &raw mut pid) };
    (error == SUCCESS).then_some(pid)
}

/// A window of another app, as Accessibility sees it.
#[derive(Debug)]
pub struct AppWindow {
    pid: i32,
    element: Owned,
}

impl AppWindow {
    /// Whether this is the window that has the focus within its app.
    #[must_use]
    pub fn is_focused(&self) -> bool {
        let Ok(app) = application(self.pid) else {
            return false;
        };
        // SAFETY: `app` is an accessibility element.
        let Some(focused) = (unsafe { attribute(app.as_object(), "AXFocusedWindow") }) else {
            return false;
        };
        // SAFETY: both are live objects.
        unsafe { cf::equal(focused.as_object(), self.element.as_object()) }
    }
}

/// Raises the first window of process `pid` whose title `matches`: shows it if it is minimized,
/// raises it and makes it the app's main window. `None` when no window matches or the app does
/// not answer. macOS waits up to 6 seconds for an app's answer.
pub fn raise_window(
    pid: i32,
    mut matches: impl FnMut(&str) -> bool,
) -> io::Result<Option<AppWindow>> {
    let app = application(pid)?;
    // SAFETY: `app` is an accessibility element.
    let Some(windows) = (unsafe { attribute(app.as_object(), "AXWindows") }) else {
        return Ok(None);
    };
    // SAFETY: `windows` is a live object.
    for window in unsafe { cf::array_values(windows.as_object()) } {
        // SAFETY: `windows` keeps `window` alive.
        if unsafe { title(window) }.is_some_and(|title| matches(&title)) {
            // SAFETY: as above, and `title` checked that it is an accessibility element.
            unsafe { raise(window) }?;
            // SAFETY: as above.
            let element = unsafe { Owned::retain(window) };
            return Ok(element.map(|element| AppWindow { pid, element }));
        }
    }
    Ok(None)
}

pub(super) fn bring_to_front(pid: i32) -> io::Result<()> {
    let app = application(pid)?;
    // SAFETY: `app` is an accessibility element, and the value is the constant boolean.
    unsafe { set(app.as_object(), "AXFrontmost", cf::kCFBooleanTrue) }
}

/// # Safety
///
/// `element` is a live accessibility element.
unsafe fn attribute(element: Object, name: &str) -> Option<Owned> {
    let name = cf::string(name).ok()?;
    let mut value = ptr::null();
    // SAFETY: the caller promises the element, `name` is a live string, and `value` receives
    // an object the caller owns.
    let error = unsafe { AXUIElementCopyAttributeValue(element, name.as_object(), &raw mut value) };
    if error != SUCCESS {
        return None;
    }
    // SAFETY: a Copy function hands over the reference it returns.
    unsafe { Owned::new(value) }
}

fn application(pid: i32) -> io::Result<Owned> {
    // SAFETY: a Create function hands over the reference it returns.
    unsafe { Owned::new(AXUIElementCreateApplication(pid)) }
        .ok_or_else(|| io::Error::other("cannot make an accessibility element"))
}

/// # Safety
///
/// `window` is a live Core Foundation object.
unsafe fn title(window: Object) -> Option<String> {
    // SAFETY: the caller promises a live object.
    if !unsafe { cf::has_type(window, AXUIElementGetTypeID()) } {
        return None;
    }
    // SAFETY: `window` is an accessibility element.
    let title = unsafe { attribute(window, "AXTitle") }?;
    // SAFETY: `title` is a live object.
    unsafe { cf::string_value(title.as_object()) }
}

/// # Safety
///
/// `window` is a live accessibility element.
unsafe fn raise(window: Object) -> io::Result<()> {
    // SAFETY: the caller promises the element.
    if unsafe { is_minimized(window) } {
        // SAFETY: as above, and the value is the constant boolean.
        unsafe { set(window, "AXMinimized", cf::kCFBooleanFalse) }?;
    }
    let action = cf::string("AXRaise")?;
    // SAFETY: the caller promises the element, and `action` is a live string.
    let error = unsafe { AXUIElementPerformAction(window, action.as_object()) };
    check(error, "AXRaise")?;
    // SAFETY: as above, and the value is the constant boolean.
    unsafe { set(window, "AXMain", cf::kCFBooleanTrue) }
}

/// # Safety
///
/// `window` is a live accessibility element.
unsafe fn is_minimized(window: Object) -> bool {
    // SAFETY: the caller promises the element.
    let Some(minimized) = (unsafe { attribute(window, "AXMinimized") }) else {
        return false;
    };
    // SAFETY: both are live objects.
    unsafe { cf::equal(minimized.as_object(), cf::kCFBooleanTrue) }
}

/// # Safety
///
/// `element` is a live accessibility element, and `value` a live Core Foundation object.
unsafe fn set(element: Object, name: &str, value: Object) -> io::Result<()> {
    let attribute = cf::string(name)?;
    // SAFETY: the caller promises the element and the value, and `attribute` is a live string.
    let error = unsafe { AXUIElementSetAttributeValue(element, attribute.as_object(), value) };
    check(error, name)
}

/// The `AXError` that `step` returned, as an error unless it is `kAXErrorSuccess`.
fn check(error: i32, step: &str) -> io::Result<()> {
    if error == SUCCESS {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{step} failed with AXError {error}"
    )))
}
