//! On X11 and Wayland the clipboard lasts only while the process that set it runs. A command that
//! sets it runs in a second `letme` process, which stays in the background until another program
//! takes the clipboard, and on Windows and macOS ends at once. The first process returns once the
//! second has done the command.

use std::env;
use std::io::{self, Read, Write};
use std::process::{Child, Command, Stdio};

use letme::{Capability, LetMe};

use crate::args;
use crate::error::CliError;
use crate::output;

/// The first argument of the background process. Not for people: `letme` passes it to itself.
pub(crate) const FLAG: &str = "--clipboard-keeper";

/// What the background process writes to stdout once it has done the command.
const DONE: u8 = b'\n';

/// Starts the background process with the same arguments, gives it stdin for `copy`, and returns
/// once it has done the command, or with its exit code when it failed.
pub(crate) fn hand_off(arguments: &[String], command: &args::Command) -> Result<(), CliError> {
    let copies = matches!(command, args::Command::Copy { .. });
    if copies && !LetMe::can(Capability::Clipboard)? {
        return Err(letme::Error::Unsupported(Capability::Clipboard).into());
    }
    let mut child = start(arguments, copies).map_err(CliError::Keeper)?;
    if let Some(mut stdin) = child.stdin.take() {
        let mut data = Vec::new();
        io::stdin()
            .read_to_end(&mut data)
            .map_err(CliError::Input)?;
        forward(&data, &mut stdin)?;
    }
    if done(&mut child).map_err(CliError::Keeper)? {
        return Ok(());
    }
    relay_failure(&mut child)
}

pub(crate) fn serve(arguments: &[String]) -> Result<(), CliError> {
    crate::run::execute(args::parse(arguments)?)?;
    output::stdout(&[DONE])?;
    LetMe::keep_clipboard()?;
    Ok(())
}

/// The background process gets pipes, not the terminal: a process that holds the terminal keeps
/// it open, and an SSH session would not end. Its own process group keeps it out of the signals
/// the terminal sends, such as Ctrl+C.
fn start(arguments: &[String], copies: bool) -> io::Result<Child> {
    let mut command = Command::new(env::current_exe()?);
    command
        .arg(FLAG)
        .args(arguments)
        .current_dir("/")
        .stdin(if copies {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    letme_sys::detach(&mut command).spawn()
}

/// A process that stopped reading has failed, and its own message says why.
fn forward(data: &[u8], child: &mut impl Write) -> Result<(), CliError> {
    match child.write_all(data) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(CliError::Keeper(error)),
        _ => Ok(()),
    }
}

/// `false` when the process ended without doing the command.
fn done(child: &mut Child) -> io::Result<bool> {
    let Some(stdout) = child.stdout.as_mut() else {
        return Ok(false);
    };
    let mut byte = [0];
    match stdout.read(&mut byte) {
        Ok(1) => Ok(byte == [DONE]),
        Ok(_) => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => done(child),
        Err(error) => Err(error),
    }
}

fn relay_failure(child: &mut Child) -> Result<(), CliError> {
    let mut message = Vec::new();
    if let Some(stderr) = child.stderr.as_mut() {
        stderr.read_to_end(&mut message).map_err(CliError::Keeper)?;
    }
    let status = child.wait().map_err(CliError::Keeper)?;
    output::stderr(&String::from_utf8_lossy(&message));
    Err(failure(&message, status.code()))
}

/// A process that ends without writing why, or without a failing exit code, was killed or broke
/// before it could tell.
fn failure(message: &[u8], code: Option<i32>) -> CliError {
    let code = code.and_then(|code| u8::try_from(code).ok());
    match code {
        Some(code) if code != 0 && !message.is_empty() => CliError::Reported(code),
        Some(_) | None => CliError::KeeperEnded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Closed;

    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_process_that_stopped_reading_leaves_its_own_error_to_report() {
        assert!(forward(b"data", &mut Closed).is_ok());
    }

    #[test]
    fn a_process_that_ends_without_saying_why_is_reported_as_ended() {
        assert!(matches!(failure(b"", None), CliError::KeeperEnded));
        assert!(matches!(failure(b"", Some(1)), CliError::KeeperEnded));
        assert!(matches!(failure(b"", Some(0)), CliError::KeeperEnded));
        assert!(matches!(
            failure(b"letme: no window\n", Some(1)),
            CliError::Reported(1)
        ));
    }
}
