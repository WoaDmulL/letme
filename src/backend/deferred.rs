//! Backends that connect on first use. Starting a remote desktop session can open the portal's
//! dialog, and `Session::connect` runs on the first call of any kind, so the session starts only
//! when a call needs what it gives. The keyboard, pointer and clipboard here share one
//! connection.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::{Backends, Clipboard, Direction, Keeper, Keyboard, Pointer};
use crate::{Button, Capability, Combo, Content, Error, Key, Result};

pub(crate) struct Connected {
    pub(crate) backends: Backends,
    #[expect(dead_code, reason = "held for its drop, which ends the session")]
    pub(crate) keep: Box<dyn Send>,
}

type Connect = Box<dyn FnMut() -> Result<Connected> + Send>;
type Guard = Box<dyn Fn() -> Result<()> + Send>;

struct State {
    connect: Connect,
    connected: Option<Connected>,
}

/// One connection, made by the first call that needs it. A failed connection is tried again by
/// the next call; [`Error::Disconnected`] drops it, so the next call connects again.
#[derive(Clone)]
pub(crate) struct Deferred(Arc<Mutex<State>>);

impl Deferred {
    pub(crate) fn new(connect: impl FnMut() -> Result<Connected> + Send + 'static) -> Self {
        Self(Arc::new(Mutex::new(State {
            connect: Box::new(connect),
            connected: None,
        })))
    }

    pub(crate) fn keyboard(&self) -> Box<dyn Keyboard> {
        Box::new(DeferredKeyboard(self.clone()))
    }

    pub(crate) fn pointer(&self) -> Box<dyn Pointer> {
        Box::new(DeferredPointer(self.clone()))
    }

    /// `read_guard` runs before a read that would connect, and its error is the read's: reading
    /// must not open a dialog.
    pub(crate) fn clipboard(
        &self,
        read_guard: impl Fn() -> Result<()> + Send + 'static,
    ) -> Box<dyn Clipboard> {
        Box::new(DeferredClipboard {
            deferred: self.clone(),
            read_guard: Box::new(read_guard),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_connected(&self) -> bool {
        self.lock().connected.is_some()
    }

    fn with<B: ?Sized, T>(
        &self,
        capability: Capability,
        pick: impl FnOnce(&mut Backends) -> Option<&mut B>,
        action: impl FnOnce(&mut B) -> Result<T>,
    ) -> Result<T> {
        let mut state = self.lock();
        let State { connect, connected } = &mut *state;
        let live = match connected {
            Some(live) => live,
            None => connected.insert(connect()?),
        };
        let backend = pick(&mut live.backends).ok_or(Error::Unsupported(capability))?;
        let result = action(backend);
        if matches!(result, Err(Error::Disconnected(_))) {
            *connected = None;
        }
        result
    }

    fn with_connected_clipboard<T>(
        &self,
        action: impl FnOnce(&mut dyn Clipboard) -> T,
    ) -> Option<T> {
        let mut state = self.lock();
        let clipboard = state
            .connected
            .as_mut()?
            .backends
            .clipboard
            .as_deref_mut()?;
        Some(action(clipboard))
    }
}

struct DeferredKeyboard(Deferred);

impl DeferredKeyboard {
    fn with<T>(
        &self,
        action: impl FnOnce(&mut (dyn Keyboard + 'static)) -> Result<T>,
    ) -> Result<T> {
        self.0.with(
            Capability::Keyboard,
            |backends| backends.keyboard.as_deref_mut(),
            action,
        )
    }
}

impl Keyboard for DeferredKeyboard {
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        self.with(|keyboard| keyboard.key(key, direction))
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        self.with(|keyboard| keyboard.type_text(text))
    }

    fn modifiers_held(&mut self) -> Result<bool> {
        self.with(Keyboard::modifiers_held)
    }

    fn can_type(&mut self, text: &str) -> Result<bool> {
        self.with(|keyboard| keyboard.can_type(text))
    }

    fn paste_combo(&mut self) -> Result<Option<Combo>> {
        self.with(Keyboard::paste_combo)
    }
}

struct DeferredPointer(Deferred);

impl DeferredPointer {
    fn with<T>(&self, action: impl FnOnce(&mut (dyn Pointer + 'static)) -> Result<T>) -> Result<T> {
        self.0.with(
            Capability::Pointer,
            |backends| backends.pointer.as_deref_mut(),
            action,
        )
    }
}

impl Pointer for DeferredPointer {
    fn move_to(&mut self, x: i32, y: i32) -> Result<()> {
        self.with(|pointer| pointer.move_to(x, y))
    }

    fn move_by(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.with(|pointer| pointer.move_by(dx, dy))
    }

    fn button(&mut self, button: Button, direction: Direction) -> Result<()> {
        self.with(|pointer| pointer.button(button, direction))
    }

    fn scroll(&mut self, dx: i32, dy: i32) -> Result<()> {
        self.with(|pointer| pointer.scroll(dx, dy))
    }
}

struct DeferredClipboard {
    deferred: Deferred,
    read_guard: Guard,
}

impl DeferredClipboard {
    fn with<T>(
        &self,
        action: impl FnOnce(&mut (dyn Clipboard + 'static)) -> Result<T>,
    ) -> Result<T> {
        self.deferred.with(
            Capability::Clipboard,
            |backends| backends.clipboard.as_deref_mut(),
            action,
        )
    }
}

impl Clipboard for DeferredClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        self.with(|clipboard| clipboard.write(content))
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        if !self.deferred.is_connected() {
            (self.read_guard)()?;
        }
        self.with(|clipboard| clipboard.read(mime))
    }

    fn save(&mut self) -> Result<Vec<Content>> {
        self.with(Clipboard::save)
    }

    fn restore(&mut self, saved: Vec<Content>) -> Result<()> {
        self.with(|clipboard| clipboard.restore(saved))
    }

    /// Never connects: without a connection nothing was written.
    fn wait_for_reader(&mut self, timeout: Duration) {
        self.deferred
            .with_connected_clipboard(|clipboard| clipboard.wait_for_reader(timeout));
    }

    fn keeper(&mut self) -> Option<Keeper> {
        self.deferred
            .with_connected_clipboard(|clipboard| clipboard.keeper())
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::Permission;

    /// A keyboard whose `type_text` calls return these results in turn, then `Ok`.
    struct Scripted(Vec<Result<()>>);

    impl Keyboard for Scripted {
        fn key(&mut self, _key: Key, _direction: Direction) -> Result<()> {
            Ok(())
        }

        fn type_text(&mut self, _text: &str) -> Result<()> {
            if self.0.is_empty() {
                return Ok(());
            }
            self.0.remove(0)
        }
    }

    fn connected(results: Vec<Result<()>>) -> Connected {
        Connected {
            backends: Backends {
                keyboard: Some(Box::new(Scripted(results))),
                ..Backends::default()
            },
            keep: Box::new(()),
        }
    }

    fn counting(connects: &Arc<AtomicU32>) -> Deferred {
        let connects = Arc::clone(connects);
        Deferred::new(move || {
            connects.fetch_add(1, Ordering::Relaxed);
            Ok(connected(Vec::new()))
        })
    }

    #[test]
    fn nothing_connects_before_the_first_call_that_needs_it() {
        let connects = Arc::new(AtomicU32::new(0));
        let deferred = counting(&connects);
        let mut keyboard = deferred.keyboard();
        let mut clipboard = deferred.clipboard(|| Ok(()));
        clipboard.wait_for_reader(Duration::ZERO);
        assert!(clipboard.keeper().is_none());
        assert_eq!(connects.load(Ordering::Relaxed), 0);
        keyboard.type_text("hi").unwrap();
        keyboard.key(Key::Char('a'), Direction::Press).unwrap();
        deferred.pointer().move_by(1, 1).unwrap_err();
        assert_eq!(connects.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_backend_the_connection_lacks_is_unsupported() {
        let connects = Arc::new(AtomicU32::new(0));
        let error = counting(&connects).pointer().move_by(1, 1).unwrap_err();
        assert!(matches!(error, Error::Unsupported(Capability::Pointer)));
    }

    #[test]
    fn a_read_before_any_connection_asks_the_guard_first() {
        let connects = Arc::new(AtomicU32::new(0));
        let deferred = counting(&connects);
        let mut clipboard =
            deferred.clipboard(|| Err(Error::NotPermitted(Permission::RemoteDesktop)));
        let refused = clipboard.read("text/plain").unwrap_err();
        assert!(matches!(
            refused,
            Error::NotPermitted(Permission::RemoteDesktop)
        ));
        assert_eq!(connects.load(Ordering::Relaxed), 0);
        deferred.keyboard().type_text("x").unwrap();
        let lacking = clipboard.read("text/plain").unwrap_err();
        assert!(matches!(lacking, Error::Unsupported(Capability::Clipboard)));
    }

    #[test]
    fn a_failed_connection_is_tried_again_and_a_lost_one_is_dropped() {
        let attempts = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&attempts);
        let deferred = Deferred::new(move || match counted.fetch_add(1, Ordering::Relaxed) {
            0 => Err(Error::NotPermitted(Permission::RemoteDesktop)),
            1 => Ok(connected(vec![Err(Error::Disconnected(
                io::ErrorKind::BrokenPipe.into(),
            ))])),
            _ => Ok(connected(Vec::new())),
        });
        let mut keyboard = deferred.keyboard();
        assert!(matches!(
            keyboard.type_text("a"),
            Err(Error::NotPermitted(_))
        ));
        assert!(matches!(
            keyboard.type_text("a"),
            Err(Error::Disconnected(_))
        ));
        keyboard.type_text("a").unwrap();
        keyboard.type_text("a").unwrap();
        assert_eq!(attempts.load(Ordering::Relaxed), 3);
    }
}
