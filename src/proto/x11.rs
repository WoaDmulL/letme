//! The X11 core protocol and the XTEST extension, little-endian, as far as `letme` needs them.

mod authority;
mod display;
pub(crate) mod packet;
mod request;
mod setup;

pub(crate) use authority::find_cookie;
pub(crate) use display::{Socket, parse_display};
pub(crate) use packet::{Event, Packet, SelectionRequest, XError, packet_length, read_packet};
pub(crate) use request::*;
pub(crate) use setup::{Setup, SetupReply, read_setup, setup_length, setup_request};

pub(crate) const NONE: u32 = 0;
pub(crate) const CURRENT_TIME: u32 = 0;
pub(crate) const ANY_PROPERTY_TYPE: u32 = 0;
pub(crate) const ATOM: u32 = 4;
pub(crate) const WM_CLASS: u32 = 67;
pub(crate) const WM_NAME: u32 = 39;
pub(crate) const NO_SYMBOL: u32 = 0;

/// The bits of a modifier mask.
pub(crate) mod modifier {
    pub(crate) const LOCK: u8 = 0x02;
}

pub(crate) mod event_mask {
    pub(crate) const PROPERTY_CHANGE: u32 = 0x0040_0000;
    pub(crate) const SUBSTRUCTURE_NOTIFY: u32 = 0x0008_0000;
    pub(crate) const SUBSTRUCTURE_REDIRECT: u32 = 0x0010_0000;
}

/// The event types `FakeInput` sends.
pub(crate) mod fake {
    pub(crate) const KEY_PRESS: u8 = 2;
    pub(crate) const KEY_RELEASE: u8 = 3;
    pub(crate) const BUTTON_PRESS: u8 = 4;
    pub(crate) const BUTTON_RELEASE: u8 = 5;
    pub(crate) const MOTION: u8 = 6;
}
