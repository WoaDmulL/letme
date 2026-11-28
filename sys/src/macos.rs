mod accessibility;
mod apps;
mod cf;
mod events;
mod layout;
mod objc;
mod pasteboard;

use std::ffi::c_void;

pub use accessibility::{
    AppWindow, ask_for_trust, focused_app, is_trusted, raise_window, secure_input_enabled,
};
pub use apps::{RunningApp, activate, running_app, running_apps, window_owners};
pub use events::{
    Direction, double_click_interval, is_on_a_display, modifier_flags, pointer_location,
    post_button, post_character, post_key, post_motion, post_scroll,
};
pub use layout::Layout;
pub use pasteboard::{
    PasteboardType, pasteboard_types, read_pasteboard, write_pasteboard, write_pasteboard_types,
};

/// A Core Foundation object or an Objective-C object: `CFTypeRef` and `id` alike.
type Object = *const c_void;
