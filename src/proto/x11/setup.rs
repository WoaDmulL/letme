use crate::proto::{Reader, Writer};

/// What `letme` keeps from the server's setup reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Setup {
    pub(crate) resource_id_base: u32,
    pub(crate) resource_id_mask: u32,
    /// The largest request the server accepts, in bytes.
    pub(crate) max_request_bytes: usize,
    pub(crate) min_keycode: u8,
    pub(crate) max_keycode: u8,
    /// The root window of each screen, in screen order.
    pub(crate) roots: Vec<u32>,
}

impl Setup {
    /// The id of this client's `index`-th resource, or `None` once the id range is used up.
    /// Ids are the base with the index shifted into the mask's bits.
    pub(crate) fn resource_id(&self, index: u32) -> Option<u32> {
        let shift = self.resource_id_mask.trailing_zeros();
        let largest = self.resource_id_mask.checked_shr(shift)?;
        if index > largest {
            return None;
        }
        Some(self.resource_id_base | index.checked_shl(shift)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SetupReply {
    Accepted(Setup),
    /// The server's reason, such as "Authorization required".
    Refused(String),
}

pub(crate) fn setup_request(auth_name: &[u8], auth_data: &[u8]) -> Option<Vec<u8>> {
    let mut writer = Writer::default();
    writer
        .u8(b'l')
        .zeros(1)
        .u16(11)
        .u16(0)
        .u16(u16::try_from(auth_name.len()).ok()?)
        .u16(u16::try_from(auth_data.len()).ok()?)
        .zeros(2)
        .bytes(auth_name)
        .pad()
        .bytes(auth_data)
        .pad();
    Some(writer.into_bytes())
}

/// The whole reply's length, from its first 8 bytes.
pub(crate) fn setup_length(head: [u8; 8]) -> Option<usize> {
    let mut reader = Reader::new(&head);
    reader.skip(6)?;
    let words = reader.u16()?;
    usize::from(words).checked_mul(4)?.checked_add(8)
}

pub(crate) fn read_setup(reply: &[u8]) -> Option<SetupReply> {
    let mut reader = Reader::new(reply);
    let status = reader.u8()?;
    let reason_length = reader.u8()?;
    reader.skip(6)?;
    match status {
        1 => read_accepted(reader).map(SetupReply::Accepted),
        0 => {
            let reason = reader.bytes(usize::from(reason_length))?;
            Some(SetupReply::Refused(
                String::from_utf8_lossy(reason).into_owned(),
            ))
        }
        _ => {
            let reason = reader.rest();
            let reason = String::from_utf8_lossy(reason);
            Some(SetupReply::Refused(
                reason.trim_end_matches('\0').to_owned(),
            ))
        }
    }
}

fn read_accepted(mut reader: Reader<'_>) -> Option<Setup> {
    reader.skip(4)?;
    let resource_id_base = reader.u32()?;
    let resource_id_mask = reader.u32()?;
    if resource_id_mask == 0 {
        return None;
    }
    reader.skip(4)?;
    let vendor_length = usize::from(reader.u16()?);
    let max_request_words = reader.u16()?;
    let screens = reader.u8()?;
    let formats = reader.u8()?;
    reader.skip(4)?;
    let min_keycode = reader.u8()?;
    let max_keycode = reader.u8()?;
    reader.skip(4)?;
    reader.skip(vendor_length)?;
    reader.skip_padding(vendor_length)?;
    reader.skip(usize::from(formats).checked_mul(8)?)?;
    let mut roots = Vec::new();
    for _ in 0..screens {
        roots.push(read_screen(&mut reader)?);
    }
    Some(Setup {
        resource_id_base,
        resource_id_mask,
        max_request_bytes: usize::from(max_request_words).checked_mul(4)?,
        min_keycode,
        max_keycode,
        roots,
    })
}

/// Returns the root window and moves past the screen's depths and visuals.
fn read_screen(reader: &mut Reader<'_>) -> Option<u32> {
    let root = reader.u32()?;
    reader.skip(35)?;
    let depths = reader.u8()?;
    for _ in 0..depths {
        reader.skip(2)?;
        let visuals = reader.u16()?;
        reader.skip(4)?;
        reader.skip(usize::from(visuals).checked_mul(24)?)?;
    }
    Some(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_request_carries_the_cookie_padded() {
        let request = setup_request(b"MIT-MAGIC-COOKIE-1", &[7; 16]).unwrap();
        assert_eq!(&request[..12], [b'l', 0, 11, 0, 0, 0, 18, 0, 16, 0, 0, 0]);
        assert_eq!(&request[12..30], b"MIT-MAGIC-COOKIE-1");
        assert_eq!(&request[30..32], [0, 0]);
        assert_eq!(&request[32..], [7; 16]);
    }

    fn accepted_reply() -> Vec<u8> {
        let mut writer = Writer::default();
        writer.u8(1).zeros(1).u16(11).u16(0).u16(0);
        writer.u32(0).u32(0x0040_0000).u32(0x001f_ffff).u32(0);
        writer
            .u16(3)
            .u16(0xffff)
            .u8(1)
            .u8(1)
            .zeros(4)
            .u8(8)
            .u8(255)
            .zeros(4);
        writer.bytes(b"abc").pad();
        writer.zeros(8);
        writer.u32(0x0000_0501).zeros(35).u8(1);
        writer.u8(24).zeros(1).u16(1).zeros(4).zeros(24);
        writer.into_bytes()
    }

    #[test]
    fn an_accepted_reply_gives_ids_keycodes_and_roots() {
        let reply = accepted_reply();
        let expected = Setup {
            resource_id_base: 0x0040_0000,
            resource_id_mask: 0x001f_ffff,
            max_request_bytes: 0xffff * 4,
            min_keycode: 8,
            max_keycode: 255,
            roots: vec![0x0501],
        };
        assert_eq!(read_setup(&reply), Some(SetupReply::Accepted(expected)));
    }

    #[test]
    fn a_short_reply_is_unreadable_not_a_panic() {
        let reply = accepted_reply();
        for length in 0..reply.len() {
            assert_eq!(read_setup(&reply[..length]), None, "length {length}");
        }
    }

    #[test]
    fn resource_ids_fill_the_mask_then_run_out() {
        let Some(SetupReply::Accepted(mut setup)) = read_setup(&accepted_reply()) else {
            panic!("the reply is accepted");
        };
        setup.resource_id_mask = 0x0000_0700;
        assert_eq!(setup.resource_id(1), Some(0x0040_0100));
        assert_eq!(setup.resource_id(7), Some(0x0040_0700));
        assert_eq!(setup.resource_id(8), None);
    }

    #[test]
    fn a_zero_id_mask_is_unreadable() {
        let mut reply = accepted_reply();
        reply[16..20].copy_from_slice(&[0; 4]);
        assert_eq!(read_setup(&reply), None);
    }

    #[test]
    fn a_refusal_gives_the_reason() {
        let mut reply = vec![0, 22, 11, 0, 0, 0, 6, 0];
        reply.extend_from_slice(b"Authorization required\0\0");
        let refused = SetupReply::Refused("Authorization required".to_owned());
        assert_eq!(read_setup(&reply), Some(refused));
    }
}
