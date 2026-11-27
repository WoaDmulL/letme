//! The clipboard without a window. `ext_data_control_v1` and `wlr_data_control_unstable_v1` have
//! the same messages in the same order.

use crate::proto::wire::{read_message, request};

/// A request to the manager: `id` will offer data to other clients.
pub(crate) fn create_data_source(manager: u32, id: u32) -> Option<Vec<u8>> {
    request(manager, 0, |args| {
        args.object(id);
    })
}

/// A request to the manager: `id` reports the selection of `seat`.
pub(crate) fn get_data_device(manager: u32, id: u32, seat: u32) -> Option<Vec<u8>> {
    request(manager, 1, |args| {
        args.object(id).object(seat);
    })
}

/// `source` becomes the clipboard.
pub(crate) fn set_selection(device: u32, source: u32) -> Option<Vec<u8>> {
    request(device, 0, |args| {
        args.object(source);
    })
}

/// The source can give its data as `mime`.
pub(crate) fn offer(source: u32, mime: &str) -> Option<Vec<u8>> {
    request(source, 0, |args| {
        args.string(mime);
    })
}

/// The owner writes the data as `mime` into a file descriptor that travels beside the message,
/// and closes it.
pub(crate) fn receive(offer: u32, mime: &str) -> Option<Vec<u8>> {
    request(offer, 0, |args| {
        args.string(mime);
    })
}

/// Destroys a device, a source or an offer.
pub(crate) fn destroy(object: u32) -> Option<Vec<u8>> {
    request(object, 1, |_| {})
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeviceEvent {
    /// A new offer, whose types follow before the `Selection` that names it.
    DataOffer(u32),
    /// 0 means the clipboard is empty.
    Selection(u32),
    Other,
}

pub(crate) fn device_event(message: &[u8]) -> Option<DeviceEvent> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => DeviceEvent::DataOffer(args.uint()?),
        1 => DeviceEvent::Selection(args.uint()?),
        _ => DeviceEvent::Other,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OfferEvent {
    /// A type the offer can give its data as.
    Offer(String),
    Other,
}

pub(crate) fn offer_event(message: &[u8]) -> Option<OfferEvent> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => OfferEvent::Offer(args.string()?),
        _ => OfferEvent::Other,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SourceEvent {
    /// A client wants the data as this type, written into the file descriptor beside the message.
    Send(String),
    /// Another source took the clipboard.
    Cancelled,
    Other,
}

pub(crate) fn source_event(message: &[u8]) -> Option<SourceEvent> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => SourceEvent::Send(args.string()?),
        1 => SourceEvent::Cancelled,
        _ => SourceEvent::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_names_the_type_wanted() {
        let bytes = request(9, 0, |args| {
            args.string("text/plain");
        })
        .unwrap();
        let expected = SourceEvent::Send("text/plain".to_owned());
        assert_eq!(source_event(&bytes), Some(expected));
    }

    #[test]
    fn an_empty_selection_names_no_offer() {
        let bytes = request(8, 1, |args| {
            args.object(0);
        })
        .unwrap();
        assert_eq!(device_event(&bytes), Some(DeviceEvent::Selection(0)));
    }

    #[test]
    fn a_truncated_selection_is_unreadable_and_a_primary_selection_is_other() {
        let truncated = request(8, 1, |_| {}).unwrap();
        assert_eq!(device_event(&truncated), None);
        let primary = request(8, 3, |args| {
            args.object(0);
        })
        .unwrap();
        assert_eq!(device_event(&primary), Some(DeviceEvent::Other));
    }
}
