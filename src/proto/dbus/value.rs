//! D-Bus values and their marshalling. Each value starts at a multiple of its alignment, counted
//! from the start of the message; a body starts at a multiple of 8, so it is encoded from 0.

/// The specification's limit on the bytes of one array.
const MAX_ARRAY: usize = 1 << 26;
/// The specification allows 32 levels of arrays and 32 of structs.
const MAX_DEPTH: u32 = 64;
/// A signature is at most 255 bytes, so its length fits the byte before it.
const MAX_SIGNATURE: usize = 255;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value {
    Byte(u8),
    Bool(bool),
    Int16(i16),
    Uint16(u16),
    Int32(i32),
    Uint32(u32),
    Int64(i64),
    Uint64(u64),
    Double(f64),
    String(String),
    ObjectPath(String),
    Signature(String),
    /// An index into the descriptors that travel with the message.
    UnixFd(u32),
    /// `element` is the signature of each item, so an empty array still has a type.
    Array {
        element: String,
        items: Vec<Value>,
    },
    Struct(Vec<Value>),
    DictEntry(Box<(Value, Value)>),
    Variant(Box<Value>),
}

impl Value {
    pub(crate) fn string(text: impl Into<String>) -> Self {
        Self::String(text.into())
    }

    pub(crate) fn variant(value: Self) -> Self {
        Self::Variant(Box::new(value))
    }

    /// An `a{sv}`, the options and results of most methods.
    pub(crate) fn dict(entries: Vec<(&str, Self)>) -> Self {
        let items = entries
            .into_iter()
            .map(|(key, value)| {
                Self::DictEntry(Box::new((Self::string(key), Self::variant(value))))
            })
            .collect();
        Self::Array {
            element: "{sv}".to_owned(),
            items,
        }
    }

    pub(crate) fn strings(items: &[&str]) -> Self {
        Self::Array {
            element: "s".to_owned(),
            items: items.iter().map(|&item| Self::string(item)).collect(),
        }
    }

    /// `None` when an array's element is not a type.
    pub(crate) fn signature(&self) -> Option<String> {
        let mut signature = String::new();
        self.kind()?.write(&mut signature);
        Some(signature)
    }

    fn kind(&self) -> Option<Type> {
        Some(match self {
            Self::Byte(_) => Type::Byte,
            Self::Bool(_) => Type::Bool,
            Self::Int16(_) => Type::Int16,
            Self::Uint16(_) => Type::Uint16,
            Self::Int32(_) => Type::Int32,
            Self::Uint32(_) => Type::Uint32,
            Self::Int64(_) => Type::Int64,
            Self::Uint64(_) => Type::Uint64,
            Self::Double(_) => Type::Double,
            Self::String(_) => Type::String,
            Self::ObjectPath(_) => Type::ObjectPath,
            Self::Signature(_) => Type::Signature,
            Self::UnixFd(_) => Type::UnixFd,
            Self::Variant(_) => Type::Variant,
            Self::Array { element, .. } => Type::Array(Box::new(parse_element(element)?)),
            Self::Struct(fields) => {
                let mut kinds = Vec::with_capacity(fields.len());
                for field in fields {
                    kinds.push(field.kind()?);
                }
                Type::Struct(kinds)
            }
            Self::DictEntry(entry) => Type::DictEntry(Box::new((entry.0.kind()?, entry.1.kind()?))),
        })
    }

    pub(crate) fn unwrapped(&self) -> &Self {
        let mut value = self;
        while let Self::Variant(inner) = value {
            value = inner;
        }
        value
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        let (Self::String(text) | Self::ObjectPath(text) | Self::Signature(text)) =
            self.unwrapped()
        else {
            return None;
        };
        Some(text)
    }

    pub(crate) fn as_u32(&self) -> Option<u32> {
        let Self::Uint32(value) = self.unwrapped() else {
            return None;
        };
        Some(*value)
    }

    pub(crate) fn as_i32(&self) -> Option<i32> {
        let Self::Int32(value) = self.unwrapped() else {
            return None;
        };
        Some(*value)
    }

    pub(crate) fn as_bool(&self) -> Option<bool> {
        let Self::Bool(value) = self.unwrapped() else {
            return None;
        };
        Some(*value)
    }

    pub(crate) fn as_fd(&self) -> Option<u32> {
        let Self::UnixFd(index) = self.unwrapped() else {
            return None;
        };
        Some(*index)
    }

    pub(crate) fn items(&self) -> Option<&[Self]> {
        let Self::Array { items, .. } = self.unwrapped() else {
            return None;
        };
        Some(items)
    }

    pub(crate) fn as_strings(&self) -> Option<Vec<&str>> {
        self.items()?.iter().map(Self::as_str).collect()
    }

    /// The value under `key` in an `a{sv}` or another dict with string keys, through its variant.
    pub(crate) fn get(&self, key: &str) -> Option<&Self> {
        self.items()?.iter().find_map(|item| {
            let Self::DictEntry(entry) = item else {
                return None;
            };
            (entry.0.as_str() == Some(key)).then(|| entry.1.unwrapped())
        })
    }
}

/// A complete type of a signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Type {
    Byte,
    Bool,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Int64,
    Uint64,
    Double,
    String,
    ObjectPath,
    Signature,
    UnixFd,
    Variant,
    Array(Box<Type>),
    Struct(Vec<Type>),
    DictEntry(Box<(Type, Type)>),
}

pub(crate) fn parse_signature(signature: &str) -> Option<Vec<Type>> {
    if signature.len() > MAX_SIGNATURE {
        return None;
    }
    let mut rest = signature.as_bytes();
    let mut types = Vec::new();
    while !rest.is_empty() {
        types.push(parse_type(&mut rest, 0, false)?);
    }
    Some(types)
}

/// The type of an array's items, which may be a dict entry, unlike a type on its own.
fn parse_element(element: &str) -> Option<Type> {
    match <[Type; 1]>::try_from(parse_signature(&format!("a{element}"))?).ok()? {
        [Type::Array(item)] => Some(*item),
        _ => None,
    }
}

/// `in_array` allows a dict entry, which is valid only as an array's element.
fn parse_type(rest: &mut &[u8], depth: u32, in_array: bool) -> Option<Type> {
    if depth > MAX_DEPTH {
        return None;
    }
    let (&code, tail) = rest.split_first()?;
    *rest = tail;
    let deeper = depth.checked_add(1)?;
    if let Some(basic) = basic_type(code) {
        return Some(basic);
    }
    match code {
        b'v' => Some(Type::Variant),
        b'a' => parse_type(rest, deeper, true).map(|element| Type::Array(Box::new(element))),
        b'(' => {
            let mut fields = Vec::new();
            while rest.first() != Some(&b')') {
                fields.push(parse_type(rest, deeper, false)?);
            }
            *rest = rest.get(1..)?;
            (!fields.is_empty()).then_some(Type::Struct(fields))
        }
        b'{' if in_array => {
            let key = basic_type(*rest.first()?)?;
            *rest = rest.get(1..)?;
            let value = parse_type(rest, deeper, false)?;
            let (&close, after) = rest.split_first()?;
            *rest = after;
            (close == b'}').then(|| Type::DictEntry(Box::new((key, value))))
        }
        _ => None,
    }
}

fn basic_type(code: u8) -> Option<Type> {
    Some(match code {
        b'y' => Type::Byte,
        b'b' => Type::Bool,
        b'n' => Type::Int16,
        b'q' => Type::Uint16,
        b'i' => Type::Int32,
        b'u' => Type::Uint32,
        b'x' => Type::Int64,
        b't' => Type::Uint64,
        b'd' => Type::Double,
        b's' => Type::String,
        b'o' => Type::ObjectPath,
        b'g' => Type::Signature,
        b'h' => Type::UnixFd,
        _ => return None,
    })
}

impl Type {
    fn alignment(&self) -> usize {
        match self {
            Self::Byte | Self::Signature | Self::Variant => 1,
            Self::Int16 | Self::Uint16 => 2,
            Self::Bool
            | Self::Int32
            | Self::Uint32
            | Self::String
            | Self::ObjectPath
            | Self::UnixFd
            | Self::Array(_) => 4,
            Self::Int64 | Self::Uint64 | Self::Double | Self::Struct(_) | Self::DictEntry(_) => 8,
        }
    }

    fn write(&self, out: &mut String) {
        match self {
            Self::Array(element) => {
                out.push('a');
                element.write(out);
            }
            Self::Struct(fields) => {
                out.push('(');
                for field in fields {
                    field.write(out);
                }
                out.push(')');
            }
            Self::DictEntry(entry) => {
                out.push('{');
                entry.0.write(out);
                entry.1.write(out);
                out.push('}');
            }
            Self::Byte => out.push('y'),
            Self::Bool => out.push('b'),
            Self::Int16 => out.push('n'),
            Self::Uint16 => out.push('q'),
            Self::Int32 => out.push('i'),
            Self::Uint32 => out.push('u'),
            Self::Int64 => out.push('x'),
            Self::Uint64 => out.push('t'),
            Self::Double => out.push('d'),
            Self::String => out.push('s'),
            Self::ObjectPath => out.push('o'),
            Self::Signature => out.push('g'),
            Self::UnixFd => out.push('h'),
            Self::Variant => out.push('v'),
        }
    }
}

/// Writes values little-endian, each at its alignment.
#[derive(Debug, Default)]
pub(crate) struct Encoder {
    bytes: Vec<u8>,
}

impl Encoder {
    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    pub(crate) fn len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn raw(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    pub(crate) fn pad(&mut self, alignment: usize) {
        let padding = padding(self.bytes.len(), alignment);
        self.bytes
            .resize(self.bytes.len().saturating_add(padding), 0);
    }

    /// `None` when the value breaks a rule of the format: a string with a NUL, an object path
    /// or signature that is not one, an array larger than the format allows, or an item that
    /// does not have the array's type.
    pub(crate) fn value(&mut self, value: &Value) -> Option<()> {
        match value {
            Value::Byte(byte) => self.bytes.push(*byte),
            Value::Bool(flag) => self.u32(u32::from(*flag)),
            Value::Int16(number) => self.fixed(2, &number.to_le_bytes()),
            Value::Uint16(number) => self.fixed(2, &number.to_le_bytes()),
            Value::Int32(number) => self.fixed(4, &number.to_le_bytes()),
            Value::Uint32(number) | Value::UnixFd(number) => self.u32(*number),
            Value::Int64(number) => self.fixed(8, &number.to_le_bytes()),
            Value::Uint64(number) => self.fixed(8, &number.to_le_bytes()),
            Value::Double(number) => self.fixed(8, &number.to_le_bytes()),
            Value::String(text) => self.string(text)?,
            Value::ObjectPath(path) if is_object_path(path) => self.string(path)?,
            Value::ObjectPath(_) => return None,
            Value::Signature(signature) => self.signature(signature)?,
            Value::Array { element, items } => self.array(element, items)?,
            Value::Struct(fields) => self.fields(fields)?,
            Value::DictEntry(entry) => self.fields([&entry.0, &entry.1])?,
            Value::Variant(inner) => {
                self.signature(&inner.signature()?)?;
                self.value(inner)?;
            }
        }
        Some(())
    }

    fn fixed(&mut self, alignment: usize, bytes: &[u8]) {
        self.pad(alignment);
        self.bytes.extend_from_slice(bytes);
    }

    pub(crate) fn u32(&mut self, value: u32) {
        self.fixed(4, &value.to_le_bytes());
    }

    fn string(&mut self, text: &str) -> Option<()> {
        if text.contains('\0') {
            return None;
        }
        self.u32(u32::try_from(text.len()).ok()?);
        self.bytes.extend_from_slice(text.as_bytes());
        self.bytes.push(0);
        Some(())
    }

    fn signature(&mut self, signature: &str) -> Option<()> {
        parse_signature(signature)?;
        self.bytes.push(u8::try_from(signature.len()).ok()?);
        self.bytes.extend_from_slice(signature.as_bytes());
        self.bytes.push(0);
        Some(())
    }

    fn array(&mut self, element: &str, items: &[Value]) -> Option<()> {
        let element_type = parse_element(element)?;
        self.pad(4);
        let length_at = self.bytes.len();
        self.u32(0);
        self.pad(element_type.alignment());
        let start = self.bytes.len();
        for item in items {
            if item.signature().as_deref() != Some(element) {
                return None;
            }
            self.value(item)?;
        }
        let length = self.bytes.len().checked_sub(start)?;
        if length > MAX_ARRAY {
            return None;
        }
        let length = u32::try_from(length).ok()?.to_le_bytes();
        let end = length_at.checked_add(4)?;
        self.bytes.get_mut(length_at..end)?.copy_from_slice(&length);
        Some(())
    }

    fn fields<'a>(&mut self, fields: impl IntoIterator<Item = &'a Value>) -> Option<()> {
        self.pad(8);
        for field in fields {
            self.value(field)?;
        }
        Some(())
    }
}

/// The bytes from `length` to the next multiple of `alignment`, which is a power of two.
fn padding(length: usize, alignment: usize) -> usize {
    length.wrapping_neg().checked_rem(alignment).unwrap_or(0)
}

pub(crate) fn is_object_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else {
        return false;
    };
    rest.is_empty()
        || rest.split('/').all(|element| {
            !element.is_empty()
                && element
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        })
}

/// Reads values in the byte order of the message, each at its alignment. Every read past the end
/// returns `None`.
#[derive(Debug)]
pub(crate) struct Decoder<'a> {
    bytes: &'a [u8],
    position: usize,
    little: bool,
}

impl<'a> Decoder<'a> {
    pub(crate) fn new(bytes: &'a [u8], little: bool) -> Self {
        Self {
            bytes,
            position: 0,
            little,
        }
    }

    pub(crate) fn at(bytes: &'a [u8], position: usize, little: bool) -> Self {
        Self {
            bytes,
            position,
            little,
        }
    }

    pub(crate) fn position(&self) -> usize {
        self.position
    }

    pub(crate) fn value(&mut self, kind: &Type) -> Option<Value> {
        self.nested(kind, 0)
    }

    fn nested(&mut self, kind: &Type, depth: u32) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        let deeper = depth.checked_add(1)?;
        match kind {
            Type::Variant => self.variant(deeper),
            Type::Array(element) => self.array(element, deeper),
            Type::Struct(fields) => {
                self.align(8)?;
                let mut values = Vec::with_capacity(fields.len());
                for field in fields {
                    values.push(self.nested(field, deeper)?);
                }
                Some(Value::Struct(values))
            }
            Type::DictEntry(entry) => {
                self.align(8)?;
                let key = self.nested(&entry.0, deeper)?;
                let value = self.nested(&entry.1, deeper)?;
                Some(Value::DictEntry(Box::new((key, value))))
            }
            Type::Byte
            | Type::Bool
            | Type::Int16
            | Type::Uint16
            | Type::Int32
            | Type::Uint32
            | Type::Int64
            | Type::Uint64
            | Type::Double
            | Type::String
            | Type::ObjectPath
            | Type::Signature
            | Type::UnixFd => self.basic(kind),
        }
    }

    fn basic(&mut self, kind: &Type) -> Option<Value> {
        Some(match kind {
            Type::Byte => Value::Byte(self.u8()?),
            Type::Bool => Value::Bool(match self.u32()? {
                0 => false,
                1 => true,
                _ => return None,
            }),
            Type::Int16 => Value::Int16(i16::from_le_bytes(self.number()?)),
            Type::Uint16 => Value::Uint16(u16::from_le_bytes(self.number()?)),
            Type::Int32 => Value::Int32(i32::from_le_bytes(self.number()?)),
            Type::Uint32 => Value::Uint32(self.u32()?),
            Type::Int64 => Value::Int64(i64::from_le_bytes(self.number()?)),
            Type::Uint64 => Value::Uint64(u64::from_le_bytes(self.number()?)),
            Type::Double => Value::Double(f64::from_le_bytes(self.number()?)),
            Type::String => Value::String(self.string()?),
            Type::ObjectPath => {
                Value::ObjectPath(self.string().filter(|path| is_object_path(path))?)
            }
            Type::Signature => Value::Signature(self.signature()?),
            Type::UnixFd => Value::UnixFd(self.u32()?),
            Type::Variant | Type::Array(_) | Type::Struct(_) | Type::DictEntry(_) => return None,
        })
    }

    fn variant(&mut self, depth: u32) -> Option<Value> {
        let signature = self.signature()?;
        let [inner] = parse_signature(&signature)?.try_into().ok()?;
        Some(Value::variant(self.nested(&inner, depth)?))
    }

    fn array(&mut self, element: &Type, depth: u32) -> Option<Value> {
        let length = usize::try_from(self.u32()?).ok()?;
        if length > MAX_ARRAY {
            return None;
        }
        self.align(element.alignment())?;
        let end = self.position.checked_add(length)?;
        if end > self.bytes.len() {
            return None;
        }
        let mut items = Vec::new();
        while self.position < end {
            items.push(self.nested(element, depth)?);
        }
        if self.position != end {
            return None;
        }
        let mut signature = String::new();
        element.write(&mut signature);
        Some(Value::Array {
            element: signature,
            items,
        })
    }

    pub(crate) fn align(&mut self, alignment: usize) -> Option<()> {
        let padding = padding(self.position, alignment);
        self.take(padding).map(drop)
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.position.checked_add(count)?;
        let taken = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(taken)
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        self.take(1)?.first().copied()
    }

    pub(crate) fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.number::<4>()?))
    }

    /// The bytes of a number aligned to its size, least significant first.
    fn number<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.align(N)?;
        let mut bytes: [u8; N] = self.take(N)?.try_into().ok()?;
        if !self.little {
            bytes.reverse();
        }
        Some(bytes)
    }

    fn string(&mut self) -> Option<String> {
        let length = usize::try_from(self.u32()?).ok()?;
        self.text(length)
    }

    fn signature(&mut self) -> Option<String> {
        let length = usize::from(self.u8()?);
        self.text(length)
    }

    /// `length` bytes of UTF-8 without a NUL, then the NUL that ends them.
    fn text(&mut self, length: usize) -> Option<String> {
        let bytes = self.take(length)?;
        if self.u8()? != 0 || bytes.contains(&0) {
            return None;
        }
        String::from_utf8(bytes.to_vec()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(value: &Value) -> Vec<u8> {
        let mut encoder = Encoder::default();
        encoder.value(value).unwrap();
        encoder.into_bytes()
    }

    fn decode(bytes: &[u8], signature: &str, little: bool) -> Option<Value> {
        let [kind] = parse_signature(signature)?.try_into().ok()?;
        let mut decoder = Decoder::new(bytes, little);
        let value = decoder.value(&kind)?;
        (decoder.position() == bytes.len()).then_some(value)
    }

    fn round_trip(value: &Value) {
        let bytes = encode(value);
        assert_eq!(
            decode(&bytes, &value.signature().unwrap(), true).as_ref(),
            Some(value)
        );
    }

    #[test]
    fn a_string_is_its_length_then_its_bytes_then_a_nul() {
        assert_eq!(encode(&Value::string("ab")), [2, 0, 0, 0, b'a', b'b', 0]);
    }

    #[test]
    fn a_number_after_a_byte_starts_at_its_alignment() {
        let value = Value::Struct(vec![Value::Byte(7), Value::Uint64(1)]);
        let expected = [7, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(encode(&value), expected);
    }

    #[test]
    fn an_empty_array_of_structs_still_pads_to_its_first_item() {
        let value = Value::Array {
            element: "(ii)".to_owned(),
            items: Vec::new(),
        };
        assert_eq!(encode(&value), [0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn an_array_length_counts_its_items_but_not_the_padding_before_them() {
        let value = Value::Array {
            element: "t".to_owned(),
            items: vec![Value::Uint64(5)],
        };
        assert_eq!(
            encode(&value),
            [8, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn a_variant_carries_its_signature() {
        let value = Value::variant(Value::Uint32(3));
        assert_eq!(encode(&value), [1, b'u', 0, 0, 3, 0, 0, 0]);
    }

    #[test]
    fn every_type_round_trips() {
        let dict = Value::dict(vec![
            ("handle_token", Value::string("letme1")),
            ("types", Value::Uint32(3)),
            ("nested", Value::dict(vec![("on", Value::Bool(true))])),
        ]);
        let value = Value::Struct(vec![
            Value::Byte(1),
            Value::Bool(false),
            Value::Int16(-2),
            Value::Uint16(3),
            Value::Int32(-4),
            Value::Uint32(5),
            Value::Int64(-6),
            Value::Uint64(7),
            Value::Double(0.5),
            Value::string("héllo"),
            Value::ObjectPath("/org/freedesktop/portal/desktop".to_owned()),
            Value::Signature("a{sv}".to_owned()),
            Value::UnixFd(0),
            Value::strings(&["text/plain", "image/png"]),
            dict,
        ]);
        round_trip(&value);
    }

    #[test]
    fn a_big_endian_value_reads_the_same() {
        let bytes = [0, 0, 0, 2, b'h', b'i', 0, 0, 0, 0, 0, 0, 0, 0, 0, 9];
        let value = decode(&bytes, "(st)", false).unwrap();
        let expected = Value::Struct(vec![Value::string("hi"), Value::Uint64(9)]);
        assert_eq!(value, expected);
    }

    #[test]
    fn a_dict_lookup_sees_through_the_variant() {
        let dict = Value::dict(vec![
            ("session_handle", Value::string("/session/1")),
            ("devices", Value::Uint32(3)),
        ]);
        assert_eq!(
            dict.get("session_handle").and_then(Value::as_str),
            Some("/session/1")
        );
        assert_eq!(dict.get("devices").and_then(Value::as_u32), Some(3));
        assert_eq!(dict.get("missing"), None);
    }

    #[test]
    fn values_that_break_the_format_are_not_encoded() {
        let mut encoder = Encoder::default();
        assert_eq!(encoder.value(&Value::string("a\0b")), None);
        assert_eq!(
            encoder.value(&Value::ObjectPath("no/slash".to_owned())),
            None
        );
        assert_eq!(encoder.value(&Value::ObjectPath("/a//b".to_owned())), None);
        assert_eq!(encoder.value(&Value::Signature("a".to_owned())), None);
        let mixed = Value::Array {
            element: "s".to_owned(),
            items: vec![Value::Uint32(1)],
        };
        assert_eq!(encoder.value(&mixed), None);
    }

    #[test]
    fn signatures_parse_into_complete_types() {
        let types = parse_signature("ua{sv}(ii)").unwrap();
        assert_eq!(types.len(), 3);
        assert_eq!(parse_signature(""), Some(Vec::new()));
        for invalid in ["a", "(", "()", "{sv}", "a{vs}", "a{s}", "z", "(i"] {
            assert_eq!(parse_signature(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn nesting_deeper_than_the_specification_allows_is_refused() {
        let deep = "a".repeat(MAX_DEPTH as usize + 2) + "y";
        assert_eq!(parse_signature(&deep), None);
        let mut bytes = Vec::new();
        for _ in 0..=MAX_DEPTH {
            bytes.extend_from_slice(&[1, b'v', 0]);
        }
        bytes.extend_from_slice(&[1, b'y', 0, 7]);
        assert_eq!(decode(&bytes, "v", true), None);
    }

    #[test]
    fn a_short_or_inconsistent_value_is_unreadable() {
        assert_eq!(decode(&[5, 0, 0, 0, b'a'], "s", true), None);
        assert_eq!(decode(&[1, 0, 0, 0, b'a', b'b'], "s", true), None);
        assert_eq!(decode(&[2, 0, 0, 0], "b", true), None);
        assert_eq!(decode(&[0xff, 0xff, 0xff, 0x7f], "ay", true), None);
        assert_eq!(decode(&[3, 0, 0, 0, 1, 0, 0, 0], "au", true), None);
        assert_eq!(decode(&[1, b'z', 0], "v", true), None);
        assert_eq!(decode(&[1, 0, 0, 0, 0, 0], "s", true), None);
    }

    #[test]
    fn object_paths_follow_the_specification() {
        assert!(is_object_path("/"));
        assert!(is_object_path(
            "/org/freedesktop/portal/desktop/request/1_42/letme1"
        ));
        assert!(!is_object_path(""));
        assert!(!is_object_path("/trailing/"));
        assert!(!is_object_path("/dash-ed"));
    }
}
