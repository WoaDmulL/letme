//! `wl_display`: object 1, which every connection has.

use crate::proto::wire::{read_message, request};

pub(crate) const ID: u32 = 1;

/// The compositor answers on `callback` once it handled every earlier request.
pub(crate) fn sync(callback: u32) -> Option<Vec<u8>> {
    request(ID, 0, |args| {
        args.object(callback);
    })
}

pub(crate) fn get_registry(registry: u32) -> Option<Vec<u8>> {
    request(ID, 1, |args| {
        args.object(registry);
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    /// The compositor closes the connection after it.
    Error {
        object: u32,
        code: u32,
        message: String,
    },
    /// The compositor forgot the object, so its id is free.
    DeleteId(u32),
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::Error {
            object: args.uint()?,
            code: args.uint()?,
            message: args.string()?,
        },
        1 => Event::DeleteId(args.uint()?),
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_registry_is_the_second_request_of_object_1() {
        let words = [ID, (12 << 16) | 1, 2];
        let expected: Vec<u8> = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
        assert_eq!(get_registry(2), Some(expected));
    }

    #[test]
    fn an_error_names_the_object_and_the_reason() {
        let bytes = request(ID, 0, |args| {
            args.uint(7).uint(1).string("invalid method");
        })
        .unwrap();
        let expected = Event::Error {
            object: 7,
            code: 1,
            message: "invalid method".to_owned(),
        };
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn a_truncated_error_is_unreadable() {
        let bytes = request(ID, 0, |args| {
            args.uint(7);
        })
        .unwrap();
        assert_eq!(event(&bytes), None);
    }
}
