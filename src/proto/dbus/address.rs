//! Bus addresses, as `DBUS_SESSION_BUS_ADDRESS` holds them: `;`-separated transports, each with
//! `,`-separated `key=value` pairs whose values escape bytes as `%XX`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Endpoint {
    /// A socket in the file system.
    Path(Vec<u8>),
    /// A socket in Linux's abstract namespace, by its name without the leading NUL.
    Abstract(Vec<u8>),
}

/// The Unix socket endpoints of `address`, in the order to try them. Other transports, and a
/// `unix:` one without a path or an abstract name, are left out.
pub(crate) fn endpoints(address: &[u8]) -> Vec<Endpoint> {
    address
        .split(|&byte| byte == b';')
        .filter_map(endpoint)
        .collect()
}

fn endpoint(transport: &[u8]) -> Option<Endpoint> {
    let pairs = transport.strip_prefix(b"unix:")?;
    pairs.split(|&byte| byte == b',').find_map(|pair| {
        let (key, value) = split_pair(pair)?;
        match key {
            b"path" => Some(Endpoint::Path(unescape(value)?)),
            b"abstract" => Some(Endpoint::Abstract(unescape(value)?)),
            _ => None,
        }
    })
}

fn split_pair(pair: &[u8]) -> Option<(&[u8], &[u8])> {
    let equals = pair.iter().position(|&byte| byte == b'=')?;
    let key = pair.get(..equals)?;
    let value = pair.get(equals.checked_add(1)?..)?;
    Some((key, value))
}

/// `None` when a `%` is not followed by two hex digits.
fn unescape(value: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value;
    while let Some((&byte, tail)) = rest.split_first() {
        let (decoded, tail) = if byte == b'%' {
            let (&[high, low], tail) = tail.split_first_chunk::<2>()?;
            (hex_digit(high)? << 4 | hex_digit(low)?, tail)
        } else {
            (byte, tail)
        };
        bytes.push(decoded);
        rest = tail;
    }
    Some(bytes)
}

fn hex_digit(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_address_names_its_socket() {
        let endpoints = endpoints(b"unix:path=/run/user/1000/bus");
        assert_eq!(endpoints, [Endpoint::Path(b"/run/user/1000/bus".to_vec())]);
    }

    #[test]
    fn every_unix_transport_is_kept_in_order_and_others_are_skipped() {
        let address = b"tcp:host=localhost,port=1;unix:abstract=/tmp/dbus-x,guid=ab;unix:path=/b";
        let expected = [
            Endpoint::Abstract(b"/tmp/dbus-x".to_vec()),
            Endpoint::Path(b"/b".to_vec()),
        ];
        assert_eq!(endpoints(address), expected);
    }

    #[test]
    fn escaped_bytes_are_unescaped() {
        let endpoints = endpoints(b"unix:guid=1,path=/tmp/a%20b%2c");
        assert_eq!(endpoints, [Endpoint::Path(b"/tmp/a b,".to_vec())]);
    }

    #[test]
    fn a_transport_without_a_socket_or_with_a_broken_escape_is_left_out() {
        assert_eq!(endpoints(b"unix:tmpdir=/tmp"), []);
        assert_eq!(endpoints(b"unix:path=/tmp/%4"), []);
        assert_eq!(endpoints(b"unix:path=/tmp/%+1"), []);
        assert_eq!(endpoints(b""), []);
    }
}
