//! Clipboard data through a pipe, as Wayland data control and the Clipboard portal pass it: the
//! owner writes the data in and closes its end, the app that reads takes it out.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};

use crate::backend::timing;
use crate::{Error, ProtocolError, Result};

/// Writes in pieces a pipe takes at once, so a reader that stops reading cannot hold the thread.
/// `false` when the reader did not take the data. Call it only on a thread that blocked `SIGPIPE`
/// with [`letme_sys::block_sigpipe`]: a reader that closed its end would end a process that does
/// not ignore `SIGPIPE`.
pub(crate) fn send_data(fd: OwnedFd, data: &[u8]) -> bool {
    let mut pipe = File::from(fd);
    for piece in data.chunks(letme_sys::PIPE_BUF) {
        let writable = letme_sys::wait_writable(pipe.as_fd(), timing::SELECTION_REPLY);
        if !matches!(writable, Ok(true)) || pipe.write_all(piece).is_err() {
            return false;
        }
    }
    true
}

/// Everything the owner writes before it closes its end. A hung owner never closes it, so each
/// wait for more has a limit.
pub(crate) fn read_data(fd: OwnedFd) -> Result<Vec<u8>> {
    let mut reader = File::from(fd);
    let mut data = Vec::new();
    let mut chunk = [0; 16384];
    loop {
        let readable =
            letme_sys::wait_readable(reader.as_fd(), timing::SELECTION_REPLY).map_err(no_pipe)?;
        if !readable {
            return Err(Error::NoAnswer);
        }
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(data),
            Ok(count) => data.extend_from_slice(chunk.get(..count).unwrap_or(&[])),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(no_pipe(error)),
        }
    }
}

pub(crate) fn no_pipe(error: io::Error) -> Error {
    Error::Protocol(ProtocolError::caused_by(
        "the clipboard data could not pass through a pipe",
        error,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reader_that_stops_reading_does_not_hold_the_owner() {
        let (_reader, writer) = letme_sys::pipe().unwrap();
        assert!(!send_data(OwnedFd::from(writer), &vec![0; 1 << 20]));
    }

    #[test]
    fn a_reader_that_closed_its_end_does_not_take_the_data() {
        let (reader, writer) = letme_sys::pipe().unwrap();
        drop(reader);
        assert!(!send_data(OwnedFd::from(writer), b"lost"));
    }
}
