//! `wl_registry`: the globals the compositor offers, and binding one.

use crate::proto::wire::{read_message, request};

/// Creates object `id` for the global `name`.
pub(crate) fn bind(
    registry: u32,
    name: u32,
    (interface, version): (&str, u32),
    id: u32,
) -> Option<Vec<u8>> {
    request(registry, 0, |args| {
        args.uint(name).string(interface).uint(version).object(id);
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Global {
    pub(crate) name: u32,
    pub(crate) interface: String,
    pub(crate) version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Global(Global),
    GlobalRemove(u32),
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::Global(Global {
            name: args.uint()?,
            interface: args.string()?,
            version: args.uint()?,
        }),
        1 => Event::GlobalRemove(args.uint()?),
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_global_names_its_interface_and_version() {
        let bytes = request(2, 0, |args| {
            args.uint(4).string("wl_seat").uint(9);
        })
        .unwrap();
        let expected = Event::Global(Global {
            name: 4,
            interface: "wl_seat".to_owned(),
            version: 9,
        });
        assert_eq!(event(&bytes), Some(expected));
    }

    #[test]
    fn a_global_without_its_version_is_unreadable() {
        let bytes = request(2, 0, |args| {
            args.uint(4).string("wl_seat");
        })
        .unwrap();
        assert_eq!(event(&bytes), None);
    }

    #[test]
    fn bind_names_the_interface_and_version_before_the_new_id() {
        let bytes = bind(2, 4, ("wl_seat", 1), 5).unwrap();
        let (opcode, mut args) = read_message(&bytes).unwrap();
        assert_eq!(opcode, 0);
        assert_eq!(args.uint(), Some(4));
        assert_eq!(args.string().as_deref(), Some("wl_seat"));
        assert_eq!(args.uint(), Some(1));
        assert_eq!(args.uint(), Some(5));
    }
}
