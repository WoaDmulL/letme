//! A message: a fixed header, an array of header fields, then the body, which starts at a
//! multiple of 8.

use super::value::{Decoder, Encoder, Type, Value, is_object_path, parse_signature};

/// The caller does not want a reply.
pub(crate) const NO_REPLY_EXPECTED: u8 = 0x1;
/// The bus must not start a service to receive the message.
#[cfg(test)]
const NO_AUTO_START: u8 = 0x2;
/// The fixed header and the length of the header fields: enough to know the message's length.
pub(crate) const PREAMBLE: usize = 16;
/// Where the header fields start: after the byte order, kind, flags, version, body length and
/// serial.
const FIELDS_AT: usize = 12;
/// The specification's limit on one message.
const MAX_MESSAGE: usize = 1 << 27;
const LITTLE_ENDIAN: u8 = b'l';
const BIG_ENDIAN: u8 = b'B';
const VERSION: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    MethodCall,
    MethodReturn,
    Error,
    Signal,
}

impl Kind {
    fn code(self) -> u8 {
        match self {
            Self::MethodCall => 1,
            Self::MethodReturn => 2,
            Self::Error => 3,
            Self::Signal => 4,
        }
    }

    fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            1 => Self::MethodCall,
            2 => Self::MethodReturn,
            3 => Self::Error,
            4 => Self::Signal,
            _ => return None,
        })
    }
}

/// [`Message::encode`] writes the serial it is given, not `serial`, and the signature of `body`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Message {
    pub(crate) kind: Kind,
    pub(crate) flags: u8,
    pub(crate) serial: u32,
    pub(crate) path: Option<String>,
    pub(crate) interface: Option<String>,
    pub(crate) member: Option<String>,
    pub(crate) error_name: Option<String>,
    pub(crate) reply_serial: Option<u32>,
    pub(crate) destination: Option<String>,
    pub(crate) sender: Option<String>,
    /// How many descriptors travel with the message.
    pub(crate) unix_fds: u32,
    pub(crate) body: Vec<Value>,
}

/// The codes of the header fields.
mod field {
    pub(super) const PATH: u8 = 1;
    pub(super) const INTERFACE: u8 = 2;
    pub(super) const MEMBER: u8 = 3;
    pub(super) const ERROR_NAME: u8 = 4;
    pub(super) const REPLY_SERIAL: u8 = 5;
    pub(super) const DESTINATION: u8 = 6;
    pub(super) const SENDER: u8 = 7;
    pub(super) const SIGNATURE: u8 = 8;
    pub(super) const UNIX_FDS: u8 = 9;
}

impl Message {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            flags: 0,
            serial: 0,
            path: None,
            interface: None,
            member: None,
            error_name: None,
            reply_serial: None,
            destination: None,
            sender: None,
            unix_fds: 0,
            body: Vec::new(),
        }
    }

    pub(crate) fn method_call(
        destination: &str,
        path: &str,
        interface: &str,
        member: &str,
        body: Vec<Value>,
    ) -> Self {
        Self {
            destination: Some(destination.to_owned()),
            path: Some(path.to_owned()),
            interface: Some(interface.to_owned()),
            member: Some(member.to_owned()),
            body,
            ..Self::new(Kind::MethodCall)
        }
    }

    #[cfg(test)]
    pub(crate) fn signal(path: &str, interface: &str, member: &str, body: Vec<Value>) -> Self {
        Self {
            path: Some(path.to_owned()),
            interface: Some(interface.to_owned()),
            member: Some(member.to_owned()),
            body,
            ..Self::new(Kind::Signal)
        }
    }

    pub(crate) fn method_return(call: &Self, body: Vec<Value>) -> Self {
        Self {
            reply_serial: Some(call.serial),
            destination: call.sender.clone(),
            body,
            ..Self::new(Kind::MethodReturn)
        }
    }

    pub(crate) fn error(call: &Self, name: &str, text: &str) -> Self {
        Self {
            error_name: Some(name.to_owned()),
            reply_serial: Some(call.serial),
            destination: call.sender.clone(),
            body: vec![Value::string(text)],
            ..Self::new(Kind::Error)
        }
    }

    pub(crate) fn arg(&self, index: usize) -> Option<&Value> {
        self.body.get(index)
    }

    /// The message as bytes, little-endian. `None` when `serial` is 0, a field the kind needs is
    /// missing, or a value breaks a rule of the format.
    pub(crate) fn encode(&self, serial: u32) -> Option<Vec<u8>> {
        if serial == 0 || !self.has_required_fields() {
            return None;
        }
        let mut body = Encoder::default();
        let mut signature = String::new();
        for value in &self.body {
            body.value(value)?;
            signature.push_str(&value.signature()?);
        }
        let body = body.into_bytes();
        let mut message = Encoder::default();
        message.raw(&[LITTLE_ENDIAN, self.kind.code(), self.flags, VERSION]);
        message.u32(u32::try_from(body.len()).ok()?);
        message.u32(serial);
        message.value(&self.fields(signature))?;
        message.pad(8);
        if message.len().checked_add(body.len())? > MAX_MESSAGE {
            return None;
        }
        message.raw(&body);
        Some(message.into_bytes())
    }

    fn has_required_fields(&self) -> bool {
        match self.kind {
            Kind::MethodCall => self.path.is_some() && self.member.is_some(),
            Kind::Signal => {
                self.path.is_some() && self.interface.is_some() && self.member.is_some()
            }
            Kind::MethodReturn => self.reply_serial.is_some(),
            Kind::Error => self.reply_serial.is_some() && self.error_name.is_some(),
        }
    }

    fn fields(&self, signature: String) -> Value {
        let text =
            |code, text: &Option<String>| text.clone().map(|text| (code, Value::String(text)));
        let path = self
            .path
            .clone()
            .map(|path| (field::PATH, Value::ObjectPath(path)));
        let fields = [
            path,
            text(field::INTERFACE, &self.interface),
            text(field::MEMBER, &self.member),
            text(field::ERROR_NAME, &self.error_name),
            self.reply_serial
                .map(|serial| (field::REPLY_SERIAL, Value::Uint32(serial))),
            text(field::DESTINATION, &self.destination),
            text(field::SENDER, &self.sender),
            (!signature.is_empty()).then_some((field::SIGNATURE, Value::Signature(signature))),
            (self.unix_fds > 0).then_some((field::UNIX_FDS, Value::Uint32(self.unix_fds))),
        ];
        let items = fields
            .into_iter()
            .flatten()
            .map(|(code, value)| Value::Struct(vec![Value::Byte(code), Value::variant(value)]))
            .collect();
        Value::Array {
            element: "(yv)".to_owned(),
            items,
        }
    }

    /// The message `bytes` holds, all of it and nothing more. `None` when it is not one `letme`
    /// can read: a message of a kind the specification may add later is skipped, as it says.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        if message_length(bytes)? != bytes.len() {
            return None;
        }
        let (&order, rest) = bytes.split_first()?;
        let little = order == LITTLE_ENDIAN;
        let mut message = Self::new(Kind::from_code(*rest.first()?)?);
        message.flags = *rest.get(1)?;
        let mut header = Decoder::at(bytes, 4, little);
        let body_length = usize::try_from(header.u32()?).ok()?;
        message.serial = header.u32()?;
        let fields = header.value(&fields_type())?;
        let mut signature = String::new();
        for field in fields.items()? {
            message.read_field(field, &mut signature)?;
        }
        header.align(8)?;
        let body_start = header.position();
        let body = bytes.get(body_start..body_start.checked_add(body_length)?)?;
        message.body = read_body(body, &signature, little)?;
        message.has_required_fields().then_some(message)
    }

    /// Unknown fields are skipped, as the specification says.
    fn read_field(&mut self, field: &Value, signature: &mut String) -> Option<()> {
        let Value::Struct(parts) = field else {
            return None;
        };
        let [Value::Byte(code), value] = parts.as_slice() else {
            return None;
        };
        let value = value.unwrapped();
        let text = || value.as_str().map(str::to_owned);
        match *code {
            field::PATH => self.path = Some(text().filter(|path| is_object_path(path))?),
            field::INTERFACE => self.interface = Some(text()?),
            field::MEMBER => self.member = Some(text()?),
            field::ERROR_NAME => self.error_name = Some(text()?),
            field::REPLY_SERIAL => self.reply_serial = Some(value.as_u32()?),
            field::DESTINATION => self.destination = Some(text()?),
            field::SENDER => self.sender = Some(text()?),
            field::SIGNATURE => text()?.clone_into(signature),
            field::UNIX_FDS => self.unix_fds = value.as_u32()?,
            _ => {}
        }
        Some(())
    }
}

fn fields_type() -> Type {
    Type::Array(Box::new(Type::Struct(vec![Type::Byte, Type::Variant])))
}

/// How many descriptors travel with the message `bytes` holds, as its header says, also when
/// [`Message::decode`] cannot read the message; 0 when the header fields cannot be read either.
pub(crate) fn unix_fds(bytes: &[u8]) -> u32 {
    let little = bytes.first() == Some(&LITTLE_ENDIAN);
    let fields = Decoder::at(bytes, FIELDS_AT, little).value(&fields_type());
    let items = fields.as_ref().and_then(Value::items).unwrap_or_default();
    let count = items.iter().find_map(|field| {
        let Value::Struct(parts) = field else {
            return None;
        };
        match parts.as_slice() {
            [Value::Byte(field::UNIX_FDS), value] => value.as_u32(),
            _ => None,
        }
    });
    count.unwrap_or(0)
}

fn read_body(body: &[u8], signature: &str, little: bool) -> Option<Vec<Value>> {
    let mut decoder = Decoder::new(body, little);
    let mut values = Vec::new();
    for kind in parse_signature(signature)? {
        values.push(decoder.value(&kind)?);
    }
    (decoder.position() == body.len()).then_some(values)
}

/// The length of the whole message that `preamble`, its first [`PREAMBLE`] bytes, starts; `None`
/// when they cannot start a message, or name one longer than the specification allows.
pub(crate) fn message_length(preamble: &[u8]) -> Option<usize> {
    let order = *preamble.first()?;
    let little = match order {
        LITTLE_ENDIAN => true,
        BIG_ENDIAN => false,
        _ => return None,
    };
    if preamble.get(3) != Some(&VERSION) {
        return None;
    }
    let mut decoder = Decoder::at(preamble, 4, little);
    let body = usize::try_from(decoder.u32()?).ok()?;
    decoder.u32()?;
    let fields = usize::try_from(decoder.u32()?).ok()?;
    let header = PREAMBLE.checked_add(fields)?.checked_next_multiple_of(8)?;
    header
        .checked_add(body)
        .filter(|&length| length <= MAX_MESSAGE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> Message {
        Message::method_call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "Hello",
            Vec::new(),
        )
    }

    #[test]
    fn hello_encodes_each_field_at_a_multiple_of_eight() {
        let bytes = hello().encode(1).unwrap();
        let mut expected = vec![b'l', 1, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0x6d, 0, 0, 0];
        expected.extend_from_slice(&[1, 1, b'o', 0, 21, 0, 0, 0]);
        expected.extend_from_slice(b"/org/freedesktop/DBus\0\0\0");
        expected.extend_from_slice(&[2, 1, b's', 0, 20, 0, 0, 0]);
        expected.extend_from_slice(b"org.freedesktop.DBus\0\0\0\0");
        expected.extend_from_slice(&[3, 1, b's', 0, 5, 0, 0, 0]);
        expected.extend_from_slice(b"Hello\0\0\0");
        expected.extend_from_slice(&[6, 1, b's', 0, 20, 0, 0, 0]);
        expected.extend_from_slice(b"org.freedesktop.DBus\0\0\0\0");
        assert_eq!(bytes, expected);
        assert_eq!(message_length(&bytes), Some(bytes.len()));
    }

    #[test]
    fn a_method_call_round_trips_with_its_body() {
        let mut call = Message::method_call(
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.RemoteDesktop",
            "SelectDevices",
            vec![
                Value::ObjectPath("/org/freedesktop/portal/desktop/session/1_7/letme".to_owned()),
                Value::dict(vec![("types", Value::Uint32(3))]),
            ],
        );
        call.flags = NO_AUTO_START;
        let bytes = call.encode(9).unwrap();
        let decoded = Message::decode(&bytes).unwrap();
        assert_eq!(decoded, Message { serial: 9, ..call });
    }

    #[test]
    fn a_reply_answers_the_call_it_was_made_for() {
        let call = Message {
            serial: 4,
            sender: Some(":1.9".to_owned()),
            ..hello()
        };
        let reply = Message::method_return(&call, vec![Value::UnixFd(0)]);
        let reply = Message {
            unix_fds: 1,
            ..reply
        };
        let decoded = Message::decode(&reply.encode(2).unwrap()).unwrap();
        assert_eq!(decoded.kind, Kind::MethodReturn);
        assert_eq!(decoded.reply_serial, Some(4));
        assert_eq!(decoded.destination.as_deref(), Some(":1.9"));
        assert_eq!(decoded.unix_fds, 1);
        assert_eq!(decoded.arg(0), Some(&Value::UnixFd(0)));
        let error = Message::error(&call, "org.freedesktop.DBus.Error.Failed", "no");
        let error = Message::decode(&error.encode(3).unwrap()).unwrap();
        assert_eq!(
            error.error_name.as_deref(),
            Some("org.freedesktop.DBus.Error.Failed")
        );
        assert_eq!(error.arg(0).and_then(Value::as_str), Some("no"));
    }

    #[test]
    fn a_signal_names_its_interface() {
        let signal = Message::signal(
            "/org/freedesktop/portal/desktop/request/1_7/letme1",
            "org.freedesktop.portal.Request",
            "Response",
            vec![Value::Uint32(0), Value::dict(Vec::new())],
        );
        let decoded = Message::decode(&signal.encode(5).unwrap()).unwrap();
        assert_eq!(
            decoded,
            Message {
                serial: 5,
                ..signal
            }
        );
        let incomplete = Message {
            interface: None,
            ..decoded
        };
        assert_eq!(incomplete.encode(6), None);
    }

    #[test]
    fn a_big_endian_message_reads_the_same() {
        let mut bytes = vec![b'B', 2, 0, 1, 0, 0, 0, 4, 0, 0, 0, 7, 0, 0, 0, 15];
        bytes.extend_from_slice(&[5, 1, b'u', 0, 0, 0, 0, 3, 8, 1, b'g', 0, 1, b'u', 0, 0]);
        bytes.extend_from_slice(&[0, 0, 0, 42]);
        let message = Message::decode(&bytes).unwrap();
        assert_eq!(message.kind, Kind::MethodReturn);
        assert_eq!((message.serial, message.reply_serial), (7, Some(3)));
        assert_eq!(message.body, [Value::Uint32(42)]);
    }

    #[test]
    fn a_field_letme_does_not_know_is_skipped() {
        let mut bytes = vec![b'l', 2, 0, 1, 0, 0, 0, 0, 2, 0, 0, 0, 13, 0, 0, 0];
        bytes.extend_from_slice(&[5, 1, b'u', 0, 7, 0, 0, 0, 99, 1, b'y', 0, 1, 0, 0, 0]);
        let message = Message::decode(&bytes).unwrap();
        assert_eq!(
            (message.kind, message.reply_serial),
            (Kind::MethodReturn, Some(7))
        );
    }

    #[test]
    fn a_message_that_breaks_the_format_is_unreadable() {
        let bytes = hello().encode(1).unwrap();
        assert_eq!(Message::decode(&bytes[..bytes.len() - 1]), None);
        let mut kind = bytes.clone();
        kind[1] = 9;
        assert_eq!(Message::decode(&kind), None);
        let mut order = bytes.clone();
        order[0] = b'x';
        assert_eq!(message_length(&order), None);
        let mut version = bytes;
        version[3] = 2;
        assert_eq!(message_length(&version), None);
        assert_eq!(hello().encode(0), None);
    }

    #[test]
    fn the_header_counts_the_descriptors_of_a_message_letme_cannot_read() {
        let reply = Message {
            unix_fds: 2,
            ..Message::method_return(&hello(), vec![Value::UnixFd(0), Value::UnixFd(1)])
        };
        let bytes = reply.encode(2).unwrap();
        let mut kind = bytes.clone();
        kind[1] = 9;
        let mut body = bytes;
        body[4] += 4;
        body.extend_from_slice(&[0, 0, 0, 0]);
        for unreadable in [kind, body] {
            assert_eq!(Message::decode(&unreadable), None);
            assert_eq!(unix_fds(&unreadable), 2);
        }
        assert_eq!(unix_fds(&hello().encode(1).unwrap()), 0);
    }

    #[test]
    fn a_length_beyond_the_limit_is_refused() {
        let preamble = [
            b'l', 1, 0, 1, 0xff, 0xff, 0xff, 0x7f, 1, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(message_length(&preamble), None);
    }

    #[test]
    fn a_body_longer_than_its_signature_is_unreadable() {
        let mut bytes = Message::method_return(&hello(), vec![Value::Uint32(1)])
            .encode(2)
            .unwrap();
        bytes[4] += 4;
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(Message::decode(&bytes), None);
    }
}
