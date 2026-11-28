//! `ei_handshake`: object 0, which sets up the connection and ends with it.

use super::Interface;
use super::wire::{read_message, request};

pub(crate) const ID: u64 = 0;

/// The `context_type` of a client that sends input to the EIS server.
const SENDER: u32 = 2;

/// Must be the first request.
pub(crate) fn handshake_version(version: u32) -> Option<Vec<u8>> {
    request(ID, 0, |args| {
        args.uint(version);
    })
}

/// The EIS server answers with [`Event::Connection`].
pub(crate) fn finish() -> Option<Vec<u8>> {
    request(ID, 1, |_| {})
}

pub(crate) fn context_type_sender() -> Option<Vec<u8>> {
    request(ID, 2, |args| {
        args.uint(SENDER);
    })
}

/// The EIS server may show it to the user.
pub(crate) fn name(name: &str) -> Option<Vec<u8>> {
    request(ID, 3, |args| {
        args.string(name);
    })
}

/// The highest version of `interface` the client speaks.
pub(crate) fn interface_version(interface: Interface) -> Option<Vec<u8>> {
    request(ID, 4, |args| {
        args.string(interface.name()).uint(interface.version());
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    HandshakeVersion(u32),
    /// The `ei_connection` object for everything after the handshake.
    Connection {
        serial: u32,
        connection: u64,
        version: u32,
    },
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::HandshakeVersion(args.uint()?),
        2 => Event::Connection {
            serial: args.uint()?,
            connection: args.object()?,
            version: args.uint()?,
        },
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::ei::wire::HEADER;

    #[test]
    fn the_handshake_requests_are_object_0_in_protocol_order() {
        let opcodes = [
            handshake_version(1),
            finish(),
            context_type_sender(),
            name("letme"),
            interface_version(Interface::Seat),
        ]
        .map(|bytes| read_message(&bytes.unwrap()).unwrap().0);
        assert_eq!(opcodes, [0, 1, 2, 3, 4]);
        assert_eq!(&finish().unwrap()[..8], [0; 8]);
    }

    #[test]
    fn the_context_type_is_sender() {
        let bytes = context_type_sender().unwrap();
        assert_eq!(&bytes[HEADER..], 2_u32.to_ne_bytes());
    }

    #[test]
    fn an_interface_version_names_the_interface_and_its_version() {
        let bytes = interface_version(Interface::Device).unwrap();
        let (_, mut args) = read_message(&bytes).unwrap();
        assert_eq!(args.string().as_deref(), Some("ei_device"));
        assert_eq!(args.uint(), Some(3));
    }

    #[test]
    fn the_connection_event_gives_the_connection_object() {
        let bytes = request(ID, 2, |args| {
            args.uint(5).object(0xff00_0000_0000_0000).uint(1);
        })
        .unwrap();
        let expected = Event::Connection {
            serial: 5,
            connection: 0xff00_0000_0000_0000,
            version: 1,
        };
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn a_truncated_connection_event_is_unreadable() {
        let bytes = request(ID, 2, |args| {
            args.uint(5);
        })
        .unwrap();
        assert_eq!(event(&bytes), None);
    }
}
