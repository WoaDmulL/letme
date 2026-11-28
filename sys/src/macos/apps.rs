//! The running apps, from `NSRunningApplication` and the window list, and activating one.

use std::io;

use super::Object;
use super::accessibility;
use super::cf::{self, Owned};
use super::objc;

/// `NSApplicationActivationPolicyRegular`.
const REGULAR: isize = 0;

/// `NSApplicationActivateAllWindows | NSApplicationActivateIgnoringOtherApps`.
const ACTIVATE_ALL_WINDOWS_NOW: usize = 1 | 1 << 1;

/// `kCGWindowListOptionAll`: windows on and off screen, minimized ones too.
const ALL_WINDOWS: u32 = 0;
/// `kCGNullWindowID`.
const NO_WINDOW: u32 = 0;
/// `kCGNormalWindowLevel`, the layer of app windows. The desktop is below it; the Dock, the menu
/// bar and status items are above it.
const APP_WINDOW_LAYER: i32 = 0;

// CGWindow.h
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    safe fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> Object;
    safe static kCGWindowLayer: Object;
    safe static kCGWindowOwnerPID: Object;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningApp {
    pub pid: i32,
    /// Whether the app shows in the Dock and has windows that take focus.
    pub regular: bool,
    /// `None` for an app without a bundle, such as a bare executable.
    pub bundle_id: Option<String>,
}

/// The running apps whose bundle identifier is `bundle_id`.
pub fn running_apps(bundle_id: &str) -> io::Result<Vec<RunningApp>> {
    let bundle_id = cf::string(bundle_id)?;
    objc::with_pool(|| {
        let class = objc::class(c"NSRunningApplication")?;
        // SAFETY: `+ (NSArray<NSRunningApplication *> *)runningApplicationsWithBundleIdentifier:
        // (NSString *)bundleIdentifier`, with a CFString, which is an `NSString`.
        let apps = unsafe {
            objc::object_with_object(
                class,
                c"runningApplicationsWithBundleIdentifier:",
                bundle_id.as_object(),
            )
        };
        if apps.is_null() {
            return Ok(Vec::new());
        }
        let mut running = Vec::new();
        // SAFETY: `apps` is an `NSArray`, which is a CFArray, that the pool keeps alive.
        for app in unsafe { cf::array_values(apps) } {
            // SAFETY: `app` is an `NSRunningApplication` that the array keeps alive.
            running.push(unsafe { describe(app) });
        }
        Ok(running)
    })
}

/// The app of process `pid`, if one has it.
pub fn running_app(pid: i32) -> io::Result<Option<RunningApp>> {
    objc::with_pool(|| {
        let class = objc::class(c"NSRunningApplication")?;
        // SAFETY: `+ (instancetype)runningApplicationWithProcessIdentifier:(pid_t)pid`.
        let app = unsafe {
            objc::object_with_pid(class, c"runningApplicationWithProcessIdentifier:", pid)
        };
        if app.is_null() {
            return Ok(None);
        }
        // SAFETY: `app` is an `NSRunningApplication` that the pool keeps alive.
        Ok(Some(unsafe { describe(app) }))
    })
}

/// The processes that own an app window, on screen or not, front to back, each once. The window
/// list gives them without the Screen Recording permission, which only its window titles need.
pub fn window_owners() -> io::Result<Vec<i32>> {
    // SAFETY: a Copy function hands over the reference it returns.
    let list = unsafe { Owned::new(CGWindowListCopyWindowInfo(ALL_WINDOWS, NO_WINDOW)) }
        .ok_or_else(|| io::Error::other("CoreGraphics did not list the windows"))?;
    let mut windows = Vec::new();
    // SAFETY: `list` is a live object.
    for window in unsafe { cf::array_values(list.as_object()) } {
        // SAFETY: `list` keeps `window` alive.
        windows.extend(unsafe { listed_window(window) });
    }
    Ok(app_window_owners(&windows))
}

/// Activates the app of process `pid` with all its windows. `false` when no app has that
/// process.
pub fn activate(pid: i32) -> io::Result<bool> {
    objc::with_pool(|| {
        let class = objc::class(c"NSRunningApplication")?;
        // SAFETY: `+ (instancetype)runningApplicationWithProcessIdentifier:(pid_t)pid`.
        let app = unsafe {
            objc::object_with_pid(class, c"runningApplicationWithProcessIdentifier:", pid)
        };
        if app.is_null() {
            return Ok(false);
        }
        // Since macOS 14 an app activates another only when the user acted in it last, and
        // Accessibility is not bound by that. One of the two requests is enough.
        let fronted = accessibility::bring_to_front(pid);
        // SAFETY: `- (BOOL)activateWithOptions:(NSApplicationActivationOptions)options` on a live
        // `NSRunningApplication`.
        let activated = unsafe {
            objc::bool_with_unsigned(app, c"activateWithOptions:", ACTIVATE_ALL_WINDOWS_NOW)
        };
        if !activated {
            fronted?;
        }
        Ok(true)
    })
}

/// # Safety
///
/// `app` is a live `NSRunningApplication`.
unsafe fn describe(app: Object) -> RunningApp {
    // SAFETY: `- (pid_t)processIdentifier`.
    let pid = unsafe { objc::pid(app, c"processIdentifier") };
    // SAFETY: `- (NSApplicationActivationPolicy)activationPolicy`, an `NSInteger`.
    let policy = unsafe { objc::integer(app, c"activationPolicy") };
    // SAFETY: `@property(readonly, copy) NSString *bundleIdentifier`, nil without a bundle.
    let bundle = unsafe { objc::object(app, c"bundleIdentifier") };
    let bundle_id = if bundle.is_null() {
        None
    } else {
        // SAFETY: `bundle` is an `NSString`, which is a CFString, that the pool keeps alive.
        unsafe { cf::string_value(bundle) }
    };
    RunningApp {
        pid,
        regular: policy == REGULAR,
        bundle_id,
    }
}

/// One window in the window list.
struct ListedWindow {
    layer: i32,
    owner: i32,
}

/// # Safety
///
/// `window` is a Core Foundation object that lives until the call returns.
unsafe fn listed_window(window: Object) -> Option<ListedWindow> {
    // SAFETY: the caller promises a live object, and the key is a constant string.
    let layer = unsafe { cf::dictionary_value(window, kCGWindowLayer) }?;
    // SAFETY: as above.
    let owner = unsafe { cf::dictionary_value(window, kCGWindowOwnerPID) }?;
    // SAFETY: the window's dictionary keeps `layer` alive.
    let layer = unsafe { cf::i32_value(layer) }?;
    // SAFETY: the window's dictionary keeps `owner` alive.
    let owner = unsafe { cf::i32_value(owner) }?;
    Some(ListedWindow { layer, owner })
}

fn app_window_owners(windows: &[ListedWindow]) -> Vec<i32> {
    let mut owners = Vec::new();
    for window in windows {
        if window.layer == APP_WINDOW_LAYER && !owners.contains(&window.owner) {
            owners.push(window.owner);
        }
    }
    owners
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_owner_of_an_app_window_counts_once_in_the_order_of_its_front_window() {
        let windows = [
            (25, 90),
            (0, 7),
            (0, 3),
            (0, 7),
            (20, 3),
            (-2_147_483_623, 1),
            (0, 5),
        ];
        let windows: Vec<ListedWindow> = windows
            .into_iter()
            .map(|(layer, owner)| ListedWindow { layer, owner })
            .collect();
        assert_eq!(app_window_owners(&windows), [7, 3, 5]);
    }
}
