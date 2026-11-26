use std::io::{self, Write};

use crate::error::CliError;

/// A closed pipe is a normal end: the reader stopped reading, as `letme read | head` does.
pub(crate) fn stdout(bytes: &[u8]) -> Result<(), CliError> {
    let mut stdout = io::stdout().lock();
    match stdout.write_all(bytes).and_then(|()| stdout.flush()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(CliError::Output(error)),
        _ => Ok(()),
    }
}

pub(crate) fn stderr(text: &str) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a failed error report has nowhere left to go"
    )]
    let _ = io::stderr().lock().write_all(text.as_bytes());
}
