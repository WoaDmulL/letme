//! The Wayland messages `letme` sends and reads: one function per request, one reader per
//! interface's events. An opcode is the message's position in its interface, as the protocol
//! files list them. A reader gives `Other` for an event `letme` does not use, and `None` for one
//! it cannot read.

pub(crate) mod data_control;
pub(crate) mod display;
pub(crate) mod input;
pub(crate) mod output;
pub(crate) mod registry;
pub(crate) mod toplevel;

/// The interfaces `letme` binds from the registry, with the version it asks for.
pub(crate) mod interface {
    pub(crate) const SEAT: (&str, u32) = ("wl_seat", 1);
    pub(crate) const OUTPUT: (&str, u32) = ("wl_output", 1);
    pub(crate) const XDG_OUTPUT_MANAGER: (&str, u32) = ("zxdg_output_manager_v1", 1);
    pub(crate) const VIRTUAL_KEYBOARD_MANAGER: (&str, u32) = ("zwp_virtual_keyboard_manager_v1", 1);
    pub(crate) const VIRTUAL_POINTER_MANAGER: (&str, u32) = ("zwlr_virtual_pointer_manager_v1", 1);
    pub(crate) const EXT_DATA_CONTROL_MANAGER: (&str, u32) = ("ext_data_control_manager_v1", 1);
    pub(crate) const WLR_DATA_CONTROL_MANAGER: (&str, u32) = ("zwlr_data_control_manager_v1", 1);
    pub(crate) const TOPLEVEL_MANAGER: (&str, u32) = ("zwlr_foreign_toplevel_manager_v1", 1);
}
