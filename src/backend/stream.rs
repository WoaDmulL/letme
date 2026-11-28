//! Reads from the socket of a display server or an EIS server, bound by a deadline.

use std::io;
use std::os::unix::net::UnixStream;
use std::time::Instant;

use crate::{Error, Result};

/// Reads from `stream` with `read` until `buffer` holds `length` bytes. `false` when `deadline`
/// passes first; the bytes read so far stay in `buffer`, so a timeout never splits a message. A
/// closed or failed socket is [`Error::Disconnected`].
pub(crate) fn fill(
    stream: &UnixStream,
    buffer: &mut Vec<u8>,
    length: usize,
    deadline: Option<Instant>,
    mut read: impl FnMut(&mut [u8]) -> io::Result<usize>,
) -> Result<bool> {
    let mut chunk = [0; 4096];
    while buffer.len() < length {
        let timeout = match deadline {
            Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                Some(left) if !left.is_zero() => Some(left),
                _ => return Ok(false),
            },
            None => None,
        };
        stream
            .set_read_timeout(timeout)
            .map_err(Error::Disconnected)?;
        match read(&mut chunk) {
            Ok(0) => return Err(Error::Disconnected(io::ErrorKind::UnexpectedEof.into())),
            Ok(count) => buffer.extend_from_slice(chunk.get(..count).unwrap_or_default()),
            Err(error) if is_timeout(&error) || error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(Error::Disconnected(error)),
        }
    }
    Ok(true)
}

/// `set_read_timeout` reports an expired timeout as `WouldBlock` or `TimedOut`, depending on the
/// platform.
pub(crate) fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;
    use crate::backend::timing;

    fn read_from(stream: &UnixStream) -> impl FnMut(&mut [u8]) -> io::Result<usize> + '_ {
        move |chunk| {
            let mut reader = stream;
            reader.read(chunk)
        }
    }

    #[test]
    fn bytes_read_before_the_deadline_stay_for_the_next_fill() {
        let (client, mut server) = UnixStream::pair().unwrap();
        let mut buffer = Vec::new();
        server.write_all(b"half").unwrap();
        let soon = timing::deadline(timing::SILENT_SERVER_REPLY);
        assert!(!fill(&client, &mut buffer, 8, Some(soon), read_from(&client)).unwrap());
        assert_eq!(buffer, b"half");
        server.write_all(b"done").unwrap();
        assert!(fill(&client, &mut buffer, 8, None, read_from(&client)).unwrap());
        assert_eq!(buffer, b"halfdone");
    }

    #[test]
    fn a_closed_socket_is_disconnected() {
        let (client, server) = UnixStream::pair().unwrap();
        drop(server);
        let result = fill(&client, &mut Vec::new(), 1, None, read_from(&client));
        assert!(matches!(result, Err(Error::Disconnected(_))), "{result:?}");
    }
}
