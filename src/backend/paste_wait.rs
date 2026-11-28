//! The wait for the app a paste went to, where the clipboard owner learns of each read but not
//! who read: Wayland data control and the Clipboard portal.

use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use crate::backend::timing;

/// Waits for a read that starts once the paste keys can have gone out, at `keys_sent`, then until
/// reads stop for [`timing::PASTE_LINGER`]. `fetched` gives the time of each read. `false` when
/// no read starts after `keys_sent` before `timeout` passes.
pub(crate) fn wait_for_paste(
    keys_sent: Instant,
    fetched: &Receiver<Instant>,
    timeout: Duration,
) -> bool {
    let deadline = timing::deadline(timeout);
    let mut read_after_keys = false;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let wait = if read_after_keys {
            left.min(timing::PASTE_LINGER)
        } else {
            left
        };
        let Ok(read) = fetched.recv_timeout(wait) else {
            break;
        };
        read_after_keys |= read >= keys_sent;
    }
    read_after_keys
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_read_before_the_paste_keys_does_not_end_the_wait() {
        let (fetched, reads) = mpsc::channel();
        let keys_sent = timing::deadline(timing::CLIPBOARD_SETTLE);
        fetched.send(Instant::now()).unwrap();
        assert!(!wait_for_paste(keys_sent, &reads, timing::PASTE_LINGER));
        fetched.send(keys_sent).unwrap();
        assert!(wait_for_paste(keys_sent, &reads, timing::PASTE_LINGER));
    }
}
