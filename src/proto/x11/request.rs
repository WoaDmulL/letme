//! One function per request. Each returns the bytes to send, or `None` when the data is too long
//! for one request. Reply readers take the whole reply, head included.

use crate::proto::{Reader, Writer};

/// A request: opcode, one byte of data, its length in 4-byte words, then `body` padded.
fn request(opcode: u8, data: u8, body: &Writer) -> Option<Vec<u8>> {
    let body = body.as_bytes();
    let padded = body
        .len()
        .checked_add(crate::proto::bytes::padding(body.len()))?;
    let words = u16::try_from(padded.checked_add(4)? / 4).ok()?;
    let mut writer = Writer::default();
    writer.u8(opcode).u8(data).u16(words).bytes(body).pad();
    Some(writer.into_bytes())
}

fn body(build: impl FnOnce(&mut Writer)) -> Writer {
    let mut writer = Writer::default();
    build(&mut writer);
    writer
}

pub(crate) fn intern_atom(name: &str) -> Option<Vec<u8>> {
    let length = u16::try_from(name.len()).ok()?;
    request(
        16,
        0,
        &body(|w| {
            w.u16(length).zeros(2).bytes(name.as_bytes());
        }),
    )
}

pub(crate) fn read_atom(reply: &[u8]) -> Option<u32> {
    let mut reader = Reader::new(reply);
    reader.skip(8)?;
    reader.u32()
}

pub(crate) fn get_atom_name(atom: u32) -> Option<Vec<u8>> {
    request(
        17,
        0,
        &body(|w| {
            w.u32(atom);
        }),
    )
}

pub(crate) fn read_atom_name(reply: &[u8]) -> Option<String> {
    let mut reader = Reader::new(reply);
    reader.skip(8)?;
    let length = usize::from(reader.u16()?);
    reader.skip(22)?;
    let name = reader.bytes(length)?;
    String::from_utf8(name.to_vec()).ok()
}

pub(crate) struct GetProperty {
    pub(crate) window: u32,
    pub(crate) property: u32,
    pub(crate) delete: bool,
}

/// Asks for the whole value, up to what the server can send in one reply.
pub(crate) fn get_property(get: &GetProperty) -> Option<Vec<u8>> {
    request(
        20,
        u8::from(get.delete),
        &body(|w| {
            w.u32(get.window)
                .u32(get.property)
                .u32(super::ANY_PROPERTY_TYPE)
                .u32(0)
                .u32(u32::MAX / 4);
        }),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Property {
    /// [`super::NONE`] when the window has no such property.
    pub(crate) kind: u32,
    pub(crate) format: u8,
    pub(crate) value: Vec<u8>,
}

impl Property {
    /// The value as 32-bit items, such as atoms, windows or a pid.
    pub(crate) fn words(&self) -> Vec<u32> {
        let mut reader = Reader::new(&self.value);
        std::iter::from_fn(|| reader.u32()).collect()
    }
}

pub(crate) fn read_property(reply: &[u8]) -> Option<Property> {
    let mut reader = Reader::new(reply);
    reader.skip(1)?;
    let format = reader.u8()?;
    reader.skip(6)?;
    let kind = reader.u32()?;
    reader.skip(4)?;
    let items = usize::try_from(reader.u32()?).ok()?;
    reader.skip(12)?;
    let item_bytes = usize::from(format / 8);
    let value = reader.bytes(items.checked_mul(item_bytes)?)?.to_vec();
    Some(Property {
        kind,
        format,
        value,
    })
}

pub(crate) struct ChangeProperty<'a> {
    pub(crate) window: u32,
    pub(crate) property: u32,
    pub(crate) kind: u32,
    /// 8, 16 or 32: the size in bits of one item of `value`.
    pub(crate) format: u8,
    pub(crate) value: &'a [u8],
}

/// Replaces the property's value.
pub(crate) fn change_property(change: &ChangeProperty<'_>) -> Option<Vec<u8>> {
    let items = change
        .value
        .len()
        .checked_div(usize::from(change.format / 8))?;
    let items = u32::try_from(items).ok()?;
    request(
        18,
        0,
        &body(|w| {
            w.u32(change.window)
                .u32(change.property)
                .u32(change.kind)
                .u8(change.format)
                .zeros(3)
                .u32(items)
                .bytes(change.value);
        }),
    )
}

pub(crate) fn query_tree(window: u32) -> Option<Vec<u8>> {
    request(
        15,
        0,
        &body(|w| {
            w.u32(window);
        }),
    )
}

/// The window's parent, [`super::NONE`] for a root window.
pub(crate) fn read_parent(reply: &[u8]) -> Option<u32> {
    let mut reader = Reader::new(reply);
    reader.skip(12)?;
    reader.u32()
}

/// Sets which events this client gets for `window`, which can be another client's.
pub(crate) fn select_events(window: u32, event_mask: u32) -> Option<Vec<u8>> {
    const EVENT_MASK: u32 = 0x800;
    request(
        2,
        0,
        &body(|w| {
            w.u32(window).u32(EVENT_MASK).u32(event_mask);
        }),
    )
}

/// A 1×1 window that is never shown, to own selections and receive property changes.
pub(crate) fn create_input_window(id: u32, root: u32, event_mask: u32) -> Option<Vec<u8>> {
    const INPUT_ONLY: u16 = 2;
    const EVENT_MASK: u32 = 0x800;
    request(
        1,
        0,
        &body(|w| {
            w.u32(id)
                .u32(root)
                .i16(-1)
                .i16(-1)
                .u16(1)
                .u16(1)
                .u16(0)
                .u16(INPUT_ONLY);
            w.u32(0).u32(EVENT_MASK).u32(event_mask);
        }),
    )
}

pub(crate) fn set_selection_owner(owner: u32, selection: u32, time: u32) -> Option<Vec<u8>> {
    request(
        22,
        0,
        &body(|w| {
            w.u32(owner).u32(selection).u32(time);
        }),
    )
}

pub(crate) fn get_selection_owner(selection: u32) -> Option<Vec<u8>> {
    request(
        23,
        0,
        &body(|w| {
            w.u32(selection);
        }),
    )
}

pub(crate) fn read_selection_owner(reply: &[u8]) -> Option<u32> {
    read_atom(reply)
}

pub(crate) struct ConvertSelection {
    pub(crate) requestor: u32,
    pub(crate) selection: u32,
    pub(crate) target: u32,
    pub(crate) property: u32,
}

pub(crate) fn convert_selection(convert: &ConvertSelection) -> Option<Vec<u8>> {
    request(
        24,
        0,
        &body(|w| {
            w.u32(convert.requestor)
                .u32(convert.selection)
                .u32(convert.target)
                .u32(convert.property)
                .u32(super::CURRENT_TIME);
        }),
    )
}

pub(crate) fn send_event(destination: u32, event_mask: u32, event: &[u8; 32]) -> Option<Vec<u8>> {
    request(
        25,
        0,
        &body(|w| {
            w.u32(destination).u32(event_mask).bytes(event);
        }),
    )
}

/// Tells a requestor its selection request is answered. `property` is [`super::NONE`] when
/// it is refused.
pub(crate) fn selection_notify(
    time: u32,
    requestor: u32,
    selection: u32,
    target: u32,
    property: u32,
) -> [u8; 32] {
    event(31, |w| {
        w.u32(time)
            .u32(requestor)
            .u32(selection)
            .u32(target)
            .u32(property);
    })
}

pub(crate) fn client_message(window: u32, kind: u32, data: [u32; 5]) -> [u8; 32] {
    let mut message = event(33, |w| {
        w.u32(window).u32(kind);
        for word in data {
            w.u32(word);
        }
    });
    if let Some(format) = message.get_mut(1) {
        *format = 32;
    }
    message
}

/// An event's 32 bytes: the code, a zero detail and sequence, then `fields`.
fn event(code: u8, fields: impl FnOnce(&mut Writer)) -> [u8; 32] {
    let mut writer = Writer::default();
    writer.u8(code).zeros(3);
    fields(&mut writer);
    let mut bytes = [0; 32];
    for (slot, byte) in bytes.iter_mut().zip(writer.as_bytes()) {
        *slot = *byte;
    }
    bytes
}

/// A request with a reply and no effect: its reply means every earlier request is done.
pub(crate) fn get_input_focus() -> Option<Vec<u8>> {
    request(43, 0, &Writer::default())
}

/// The window with the keyboard focus. [`super::NONE`] (0) and `PointerRoot` (1) name no window.
pub(crate) fn read_input_focus(reply: &[u8]) -> Option<u32> {
    let mut reader = Reader::new(reply);
    reader.skip(8)?;
    reader.u32()
}

pub(crate) fn query_extension(name: &str) -> Option<Vec<u8>> {
    let length = u16::try_from(name.len()).ok()?;
    request(
        98,
        0,
        &body(|w| {
            w.u16(length).zeros(2).bytes(name.as_bytes());
        }),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Extension {
    Missing,
    Present { opcode: u8 },
}

pub(crate) fn read_extension(reply: &[u8]) -> Option<Extension> {
    let mut reader = Reader::new(reply);
    reader.skip(8)?;
    let present = reader.u8()? == 1;
    let opcode = reader.u8()?;
    Some(if present {
        Extension::Present { opcode }
    } else {
        Extension::Missing
    })
}

/// XKEYBOARD must be switched on for a connection before any other XKEYBOARD request.
pub(crate) fn xkb_use_extension(opcode: u8) -> Option<Vec<u8>> {
    const USE_EXTENSION: u8 = 0;
    request(
        opcode,
        USE_EXTENSION,
        &body(|w| {
            w.u16(1).u16(0);
        }),
    )
}

pub(crate) fn read_xkb_supported(reply: &[u8]) -> Option<bool> {
    let mut reader = Reader::new(reply);
    reader.skip(1)?;
    Some(reader.u8()? == 1)
}

/// The state of the core keyboard, which [`read_xkb_state`] reads.
pub(crate) fn xkb_get_state(opcode: u8) -> Option<Vec<u8>> {
    const GET_STATE: u8 = 4;
    const USE_CORE_KEYBOARD: u16 = 0x0100;
    request(
        opcode,
        GET_STATE,
        &body(|w| {
            w.u16(USE_CORE_KEYBOARD).zeros(2);
        }),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct XkbState {
    /// The modifiers of keys held down, as a mask of [`super::modifier`] bits.
    pub(crate) held: u8,
    /// The modifiers locked on, such as Caps Lock's.
    pub(crate) locked: u8,
    /// The active layout group, from 0: which pair of keymap columns holds the keysyms now.
    pub(crate) group: u8,
}

pub(crate) fn read_xkb_state(reply: &[u8]) -> Option<XkbState> {
    let mut reader = Reader::new(reply);
    reader.skip(9)?;
    let held = reader.u8()?;
    reader.skip(1)?;
    let locked = reader.u8()?;
    Some(XkbState {
        held,
        locked,
        group: reader.u8()?,
    })
}

/// Locks the modifiers in `affect` that `locks` has, and unlocks the rest of `affect`.
pub(crate) fn xkb_lock_modifiers(opcode: u8, affect: u8, locks: u8) -> Option<Vec<u8>> {
    const LATCH_LOCK_STATE: u8 = 5;
    const USE_CORE_KEYBOARD: u16 = 0x0100;
    request(
        opcode,
        LATCH_LOCK_STATE,
        &body(|w| {
            w.u16(USE_CORE_KEYBOARD).u8(affect).u8(locks).zeros(8);
        }),
    )
}

pub(crate) fn get_keyboard_mapping(first: u8, count: u8) -> Option<Vec<u8>> {
    request(
        101,
        0,
        &body(|w| {
            w.u8(first).u8(count).zeros(2);
        }),
    )
}

/// The keysyms of each keycode from the first one asked for, `per_keycode` at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Keymap {
    pub(crate) per_keycode: u8,
    pub(crate) keysyms: Vec<u32>,
}

pub(crate) fn read_keymap(reply: &[u8]) -> Option<Keymap> {
    let mut reader = Reader::new(reply);
    reader.skip(1)?;
    let per_keycode = reader.u8()?;
    reader.skip(30)?;
    let keysyms = std::iter::from_fn(|| reader.u32()).collect();
    Some(Keymap {
        per_keycode,
        keysyms,
    })
}

/// Gives `keycode` these keysyms, one for each of its `keysyms.len()` levels.
pub(crate) fn change_keyboard_mapping(keycode: u8, keysyms: &[u32]) -> Option<Vec<u8>> {
    let per_keycode = u8::try_from(keysyms.len()).ok()?;
    let mut writer = Writer::default();
    writer.u8(keycode).u8(per_keycode).zeros(2);
    for &keysym in keysyms {
        writer.u32(keysym);
    }
    request(100, 1, &writer)
}

/// XTEST `FakeInput`: a key or button press or release (`detail` is the keycode or button),
/// or a pointer motion (`detail` 0 for absolute, 1 for relative).
pub(crate) fn fake_input(opcode: u8, kind: u8, detail: u8, x: i16, y: i16) -> Option<Vec<u8>> {
    const FAKE_INPUT: u8 = 2;
    request(
        opcode,
        FAKE_INPUT,
        &body(|w| {
            w.u8(kind)
                .u8(detail)
                .zeros(2)
                .u32(0)
                .u32(super::NONE)
                .zeros(8);
            w.i16(x).i16(y).zeros(7).u8(0);
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_counts_its_words_and_pads() {
        let bytes = intern_atom("CLIPBOARD").unwrap();
        assert_eq!(bytes.len(), 20);
        assert_eq!(&bytes[..8], [16, 0, 5, 0, 9, 0, 0, 0]);
        assert_eq!(&bytes[8..17], b"CLIPBOARD");
        assert_eq!(&bytes[17..], [0, 0, 0]);
    }

    #[test]
    fn fake_input_is_36_bytes_with_the_xtest_opcode() {
        let bytes = fake_input(132, super::super::fake::KEY_PRESS, 38, 0, 0).unwrap();
        assert_eq!(bytes.len(), 36);
        assert_eq!(&bytes[..6], [132, 2, 9, 0, 2, 38]);
        let motion = fake_input(132, super::super::fake::MOTION, 0, 100, -2).unwrap();
        assert_eq!(&motion[24..28], [100, 0, 0xfe, 0xff]);
    }

    #[test]
    fn a_property_reply_gives_its_value() {
        let mut reply = vec![1, 32, 0, 0, 2, 0, 0, 0];
        reply.extend_from_slice(&33u32.to_le_bytes());
        reply.extend_from_slice(&0u32.to_le_bytes());
        reply.extend_from_slice(&2u32.to_le_bytes());
        reply.extend_from_slice(&[0; 12]);
        reply.extend_from_slice(&[5, 0, 0, 0, 6, 0, 0, 0]);
        let property = read_property(&reply).unwrap();
        assert_eq!(property.kind, 33);
        assert_eq!(property.words(), [5, 6]);
    }

    #[test]
    fn a_property_reply_shorter_than_it_claims_is_unreadable() {
        let mut reply = vec![1, 8, 0, 0, 1, 0, 0, 0];
        reply.extend_from_slice(&31u32.to_le_bytes());
        reply.extend_from_slice(&0u32.to_le_bytes());
        reply.extend_from_slice(&100u32.to_le_bytes());
        reply.extend_from_slice(&[0; 12]);
        reply.extend_from_slice(b"short");
        assert_eq!(read_property(&reply), None);
    }

    #[test]
    fn a_tree_reply_gives_the_parent() {
        let mut reply = vec![1, 0, 1, 0, 0, 0, 0, 0];
        reply.extend_from_slice(&0x100u32.to_le_bytes());
        reply.extend_from_slice(&0x0040_0002u32.to_le_bytes());
        reply.resize(32, 0);
        assert_eq!(read_parent(&reply), Some(0x0040_0002));
    }

    #[test]
    fn an_atom_name_reply_gives_the_name() {
        let mut reply = vec![1, 0, 3, 0, 2, 0, 0, 0, 7, 0];
        reply.resize(32, 0);
        reply.extend_from_slice(b"TARGETS\0");
        assert_eq!(read_atom_name(&reply).as_deref(), Some("TARGETS"));
        assert_eq!(read_atom_name(&reply[..36]), None);
    }

    #[test]
    fn a_keymap_change_gives_one_keycode_its_levels() {
        let bytes = change_keyboard_mapping(200, &[0x0101_f389, 0x0101_f389]).unwrap();
        assert_eq!(&bytes[..8], [100, 1, 4, 0, 200, 2, 0, 0]);
        assert_eq!(&bytes[8..12], 0x0101_f389u32.to_le_bytes());
    }

    #[test]
    fn a_client_message_has_format_32() {
        let message = client_message(7, 9, [2, 0, 0, 0, 0]);
        assert_eq!(&message[..12], [33, 32, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0]);
        assert_eq!(&message[12..16], [2, 0, 0, 0]);
    }

    #[test]
    fn the_xkb_state_gives_the_held_and_locked_modifiers_and_the_group() {
        let mut reply = vec![0; 32];
        reply[0] = 1;
        reply[9] = 0x40;
        reply[11] = 0x02;
        reply[12] = 1;
        let expected = XkbState {
            held: 0x40,
            locked: 0x02,
            group: 1,
        };
        assert_eq!(read_xkb_state(&reply), Some(expected));
        assert_eq!(&xkb_get_state(135).unwrap(), &[135, 4, 2, 0, 0, 1, 0, 0]);
    }

    #[test]
    fn a_lock_change_is_16_bytes_for_the_core_keyboard() {
        let bytes = xkb_lock_modifiers(135, 0x02, 0).unwrap();
        assert_eq!(bytes, [135, 5, 4, 0, 0, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_missing_extension_has_no_opcode() {
        let mut reply = vec![0; 32];
        reply[0] = 1;
        assert_eq!(read_extension(&reply), Some(Extension::Missing));
        reply[8] = 1;
        reply[9] = 132;
        let present = Extension::Present { opcode: 132 };
        assert_eq!(read_extension(&reply), Some(present));
    }
}
