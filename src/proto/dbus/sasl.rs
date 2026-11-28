//! The text exchange that opens a connection, before the first message. `letme` authenticates
//! with `EXTERNAL` and sends no identity, so the bus takes it from the socket's credentials, as
//! sd-bus does. Then it asks for file descriptor passing.

/// The NUL byte the bus expects first, then the first command.
pub(crate) const AUTH: &[u8] = b"\0AUTH EXTERNAL\r\n";
pub(crate) const BEGIN: &[u8] = b"BEGIN\r\n";
const DATA: &[u8] = b"DATA\r\n";
const NEGOTIATE_UNIX_FD: &[u8] = b"NEGOTIATE_UNIX_FD\r\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Write these bytes, then read the next line.
    Send(&'static [u8]),
    /// Write [`BEGIN`]: messages follow it. `unix_fds` says whether the bus passes descriptors.
    Begin { unix_fds: bool },
    /// The bus refused `letme`, or sent a line the exchange does not expect.
    Refused,
}

/// Where the exchange stands, after [`AUTH`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Exchange {
    #[default]
    Authenticating,
    /// Sent an empty identity.
    SentData,
    Negotiating,
}

impl Exchange {
    /// What to do after the bus sent `line`, without its `\r\n`.
    pub(crate) fn next(&mut self, line: &[u8]) -> Step {
        let command = line.split(|&byte| byte == b' ').next().unwrap_or(line);
        let (state, step) = match (*self, command) {
            (Self::Authenticating, b"DATA") => (Self::SentData, Step::Send(DATA)),
            (Self::Authenticating | Self::SentData, b"OK") => {
                (Self::Negotiating, Step::Send(NEGOTIATE_UNIX_FD))
            }
            (Self::Negotiating, b"AGREE_UNIX_FD") => (*self, Step::Begin { unix_fds: true }),
            (Self::Negotiating, b"ERROR") => (*self, Step::Begin { unix_fds: false }),
            _ => (*self, Step::Refused),
        };
        *self = state;
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_identity_then_descriptor_passing_leads_to_begin() {
        let mut exchange = Exchange::default();
        assert_eq!(exchange.next(b"DATA"), Step::Send(DATA));
        assert_eq!(
            exchange.next(b"OK 1234deadbeef"),
            Step::Send(NEGOTIATE_UNIX_FD)
        );
        assert_eq!(
            exchange.next(b"AGREE_UNIX_FD"),
            Step::Begin { unix_fds: true }
        );
    }

    #[test]
    fn a_bus_that_accepts_at_once_skips_the_identity() {
        let mut exchange = Exchange::default();
        assert_eq!(
            exchange.next(b"OK 1234deadbeef"),
            Step::Send(NEGOTIATE_UNIX_FD)
        );
        let refused = exchange.next(b"ERROR not supported");
        assert_eq!(refused, Step::Begin { unix_fds: false });
    }

    #[test]
    fn a_rejection_ends_the_exchange() {
        assert_eq!(
            Exchange::default().next(b"REJECTED DBUS_COOKIE_SHA1"),
            Step::Refused
        );
        let mut exchange = Exchange::default();
        exchange.next(b"DATA");
        assert_eq!(exchange.next(b"DATA 61"), Step::Refused);
    }
}
