//! The mutexes and channels the backends share between callers and their own threads.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A send fails only when the receiver is gone, and then no one waits for the message.
pub(crate) fn tell<T>(sender: &Sender<T>, message: T) {
    let _no_one_waits = sender.send(message);
}

/// A drop that any number of threads wait for, each with its own limit: the [`Ending`] goes with
/// what ends, such as a clipboard owner, and every clone of the [`Ended`] learns of its drop.
pub(crate) fn ending() -> (Ending, Ended) {
    let state = Arc::new(EndState::default());
    (Ending(Arc::clone(&state)), Ended(state))
}

pub(crate) struct Ending(Arc<EndState>);

#[derive(Clone)]
pub(crate) struct Ended(Arc<EndState>);

#[derive(Default)]
struct EndState {
    ended: Mutex<bool>,
    changed: Condvar,
}

impl Drop for Ending {
    fn drop(&mut self) {
        *lock(&self.0.ended) = true;
        self.0.changed.notify_all();
    }
}

impl Ended {
    /// `true` once the [`Ending`] is dropped, `false` when `timeout` passes first. `None` waits
    /// without a limit.
    pub(crate) fn wait(&self, timeout: Option<Duration>) -> bool {
        let guard = lock(&self.0.ended);
        let not_yet = |ended: &mut bool| !*ended;
        let ended = if let Some(timeout) = timeout {
            let waited = self.0.changed.wait_timeout_while(guard, timeout, not_yet);
            waited.unwrap_or_else(PoisonError::into_inner).0
        } else {
            let waited = self.0.changed.wait_while(guard, not_yet);
            waited.unwrap_or_else(PoisonError::into_inner)
        };
        *ended
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn a_wait_gives_up_at_its_limit_and_every_waiter_learns_of_the_end() {
        let (ending, ended) = ending();
        assert!(!ended.wait(Some(Duration::ZERO)));
        let waiter = thread::spawn({
            let ended = ended.clone();
            move || ended.wait(None)
        });
        drop(ending);
        assert!(waiter.join().unwrap());
        assert!(ended.wait(Some(Duration::ZERO)));
    }
}
