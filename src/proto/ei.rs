//! The ei protocol a sender client speaks, from libei 1.6.0's `proto/protocol.xml`: one function
//! per request, one reader per interface's events. An opcode is the message's position among its
//! interface's requests or events, as the protocol file lists them. A reader gives `Other` for an
//! event `letme` does not use, and `None` for one it cannot read.

pub(crate) mod connection;
pub(crate) mod device;
pub(crate) mod handshake;
pub(crate) mod input;
pub(crate) mod seat;
pub(crate) mod wire;

/// The interfaces `letme` speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interface {
    Connection,
    Callback,
    Pingpong,
    Seat,
    Device,
    Pointer,
    PointerAbsolute,
    Scroll,
    Button,
    Keyboard,
    Text,
}

impl Interface {
    /// What the handshake announces: every interface but `ei_handshake`, whose version has a
    /// request of its own. An EIS server sends objects only of interfaces the client announced.
    pub(crate) const ANNOUNCED: [Self; 11] = [
        Self::Connection,
        Self::Callback,
        Self::Pingpong,
        Self::Seat,
        Self::Device,
        Self::Pointer,
        Self::PointerAbsolute,
        Self::Scroll,
        Self::Button,
        Self::Keyboard,
        Self::Text,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Connection => "ei_connection",
            Self::Callback => "ei_callback",
            Self::Pingpong => "ei_pingpong",
            Self::Seat => "ei_seat",
            Self::Device => "ei_device",
            Self::Pointer => "ei_pointer",
            Self::PointerAbsolute => "ei_pointer_absolute",
            Self::Scroll => "ei_scroll",
            Self::Button => "ei_button",
            Self::Keyboard => "ei_keyboard",
            Self::Text => "ei_text",
        }
    }

    /// The highest version `letme` speaks. Version 3 of `ei_device` adds the `ready` request;
    /// version 2 of `ei_seat` adds `request_device`, which `letme` does not use.
    pub(crate) fn version(self) -> u32 {
        match self {
            Self::Device => 3,
            Self::Connection
            | Self::Callback
            | Self::Pingpong
            | Self::Seat
            | Self::Pointer
            | Self::PointerAbsolute
            | Self::Scroll
            | Self::Button
            | Self::Keyboard
            | Self::Text => 1,
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ANNOUNCED
            .into_iter()
            .find(|interface| interface.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_announced_interface_is_found_by_its_name() {
        assert_eq!(
            Interface::from_name("ei_pointer_absolute"),
            Some(Interface::PointerAbsolute)
        );
        assert_eq!(Interface::from_name("ei_touchscreen"), None);
        assert_eq!(Interface::from_name("ei_handshake"), None);
    }

    /// Walks the variants in order: a new one does not compile here until it has an arm, which
    /// the arm before it must lead to.
    #[test]
    fn every_interface_is_announced() {
        let after = |interface: Interface| match interface {
            Interface::Connection => Some(Interface::Callback),
            Interface::Callback => Some(Interface::Pingpong),
            Interface::Pingpong => Some(Interface::Seat),
            Interface::Seat => Some(Interface::Device),
            Interface::Device => Some(Interface::Pointer),
            Interface::Pointer => Some(Interface::PointerAbsolute),
            Interface::PointerAbsolute => Some(Interface::Scroll),
            Interface::Scroll => Some(Interface::Button),
            Interface::Button => Some(Interface::Keyboard),
            Interface::Keyboard => Some(Interface::Text),
            Interface::Text => None,
        };
        let mut next = Some(Interface::Connection);
        while let Some(interface) = next {
            assert!(Interface::ANNOUNCED.contains(&interface), "{interface:?}");
            next = after(interface);
        }
    }
}
