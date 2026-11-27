//! The system calls `letme` makes that `std` has no safe function for, each behind a safe
//! function.

#[cfg(target_os = "linux")]
#[expect(unsafe_code, reason = "letme-sys exists to make these calls")]
mod linux;
#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "letme-sys exists to make these calls")]
mod macos;

#[cfg(target_os = "linux")]
pub use linux::{
    PIPE_BUF, memfd, monotonic_millis, pipe, recv_with_fds, send_with_fds, wait_readable,
    wait_writable,
};
#[cfg(target_os = "macos")]
pub use macos::*;
