//! The system calls `letme` makes that `std` has no safe function for, each behind a safe
//! function. Only `letme` uses this crate, so its API may change in any release; `letme` depends
//! on one exact version.

#[cfg(target_os = "linux")]
#[expect(unsafe_code, reason = "letme-sys exists to make these calls")]
mod linux;
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "letme-sys exists to make these calls")]
mod macos;
#[cfg(windows)]
#[expect(unsafe_code, reason = "letme-sys exists to make these calls")]
mod windows;

#[cfg(target_os = "linux")]
pub use linux::{
    PIPE_BUF, UinputDevice, block_sigpipe, connect_abstract, memfd, monotonic_micros,
    monotonic_millis, pipe, recv_with_fds, send_all, send_with_fds, wait_readable, wait_writable,
};
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(windows)]
pub use windows::*;

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
use std::io::{self, Write};
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
use std::os::unix::net::UnixStream;
use std::process::Command;

/// Puts the process `command` starts in a process group of its own, so the signals a terminal
/// sends its foreground group, such as Ctrl+C, do not reach it.
#[cfg(unix)]
pub fn detach(command: &mut Command) -> &mut Command {
    std::os::unix::process::CommandExt::process_group(command, 0)
}

/// Does nothing: only Unix has process groups.
#[cfg(not(unix))]
pub fn detach(command: &mut Command) -> &mut Command {
    command
}

/// Sends all of `bytes` with `std`. Only Linux has `MSG_NOSIGNAL` bound here, so on other systems
/// a peer that closed the socket raises `SIGPIPE`.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn send_all(socket: &UnixStream, bytes: &[u8]) -> io::Result<()> {
    (&*socket).write_all(bytes)
}

/// Fails with `ErrorKind::Unsupported`: only Linux has an abstract socket namespace.
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub fn connect_abstract(_name: &[u8]) -> io::Result<UnixStream> {
    Err(io::ErrorKind::Unsupported.into())
}
