use std::sync::{Mutex, PoisonError};

use crate::{Button, Capability, Content, Error, IntoCombo, Result, Session, Window};

/// Every `letme` function, on one session per process. The first call connects, and all threads
/// share the session. `LetMe` has no values: call its functions, or use a [`Session`] of your own.
///
/// ```no_run
/// use letme::{Capability, LetMe, Window};
///
/// if LetMe::can(Capability::Focus)? {
///     LetMe::focus(Window::title("Inbox"))?;
/// }
/// LetMe::press("ctrl+shift+t")?;
/// LetMe::paste("text with characters the layout lacks: ü 🎉")?;
/// let clipboard = LetMe::read_text()?;
/// # Ok::<(), letme::Error>(())
/// ```
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "LetMe has no variants: it only groups the functions"
)]
pub enum LetMe {}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

impl LetMe {
    pub fn can(capability: Capability) -> Result<bool> {
        with_session(|me| Ok(me.can(capability)))
    }

    /// `\n` presses Enter and `\t` presses Tab.
    pub fn type_text(text: &str) -> Result<()> {
        with_session(|me| me.type_text(text))
    }

    /// Takes `"ctrl+shift+t"`, a [`Combo`](crate::Combo) or one [`Key`](crate::Key). Releases every
    /// key it pressed, also when a later key fails, and returns the first error.
    pub fn press(combo: impl IntoCombo) -> Result<()> {
        with_session(|me| me.press(combo))
    }

    /// Replaces the clipboard with `text` and presses Ctrl+V, or Cmd+V on macOS.
    pub fn paste(text: &str) -> Result<()> {
        with_session(|me| me.paste(text))
    }

    /// `x` and `y` count from the desktop's origin, in its own units: points on macOS, logical
    /// pixels on Wayland, pixels on X11 and Windows. On macOS the origin is the main display's
    /// top-left corner, and on Wayland the compositor's, so a display to its left or above it has
    /// negative coordinates.
    pub fn move_to(x: i32, y: i32) -> Result<()> {
        with_session(|me| me.move_to(x, y))
    }

    pub fn move_by(dx: i32, dy: i32) -> Result<()> {
        with_session(|me| me.move_by(dx, dy))
    }

    pub fn click(button: Button) -> Result<()> {
        with_session(|me| me.click(button))
    }

    /// `dx` and `dy` count wheel steps. Positive values scroll right and down.
    pub fn scroll(dx: i32, dy: i32) -> Result<()> {
        with_session(|me| me.scroll(dx, dy))
    }

    pub fn focus(window: Window) -> Result<()> {
        with_session(|me| me.focus(window))
    }

    pub fn copy(content: Content) -> Result<()> {
        with_session(|me| me.copy(content))
    }

    pub fn copy_text(text: &str) -> Result<()> {
        with_session(|me| me.copy_text(text))
    }

    /// `None` when the clipboard holds nothing of that MIME type.
    pub fn read(mime: &str) -> Result<Option<Vec<u8>>> {
        with_session(|me| me.read(mime))
    }

    /// `None` when the clipboard holds no text. Replaces invalid UTF-8 with U+FFFD.
    pub fn read_text() -> Result<Option<String>> {
        with_session(Session::read_text)
    }
}

fn with_session<T>(action: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    with_slot(&SESSION, Session::connect, action)
}

/// A failed connect or a broken connection leaves the slot empty, so the next call connects
/// again. A panic in another call leaves the session usable: every call either finishes or
/// releases what it pressed.
fn with_slot<T>(
    slot: &Mutex<Option<Session>>,
    connect: impl FnOnce() -> Result<Session>,
    action: impl FnOnce(&mut Session) -> Result<T>,
) -> Result<T> {
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    let session = match slot.take() {
        Some(session) => session,
        None => connect()?,
    };
    let result = action(slot.insert(session));
    if matches!(result, Err(Error::Disconnected(_))) {
        *slot = None;
    }
    result
}

#[cfg(test)]
mod tests {
    use std::{io, thread};

    use super::*;
    use crate::backend::fake::{self, Event, Log};
    use crate::{Capability, Error};

    fn connect_to(log: &Log) -> impl FnOnce() -> Result<Session> {
        let backends = fake::backends(log);
        move || Ok(Session::from_backends(backends))
    }

    /// For calls that must reuse the session: connecting fails them.
    fn never_connect() -> Result<Session> {
        Err(Error::Unsupported(Capability::Keyboard))
    }

    fn click(me: &mut Session) -> Result<()> {
        me.click(Button::Left)
    }

    const CLICK: [Event; 2] = [Event::Press(Button::Left), Event::Release(Button::Left)];

    #[test]
    fn the_first_call_connects_and_later_calls_reuse_the_session() {
        let log = Log::default();
        let slot = Mutex::new(None);
        with_slot(&slot, connect_to(&log), click).unwrap();
        with_slot(&slot, never_connect, click).unwrap();
        assert_eq!(log.events(), [CLICK, CLICK].concat());
    }

    #[test]
    fn a_failed_connect_is_tried_again_on_the_next_call() {
        let log = Log::default();
        let slot = Mutex::new(None);
        let refused = || Err(Error::Unsupported(Capability::Pointer));
        let result = with_slot(&slot, refused, click);
        assert!(matches!(
            result,
            Err(Error::Unsupported(Capability::Pointer))
        ));
        with_slot(&slot, connect_to(&log), click).unwrap();
        assert_eq!(log.events(), CLICK);
    }

    #[test]
    fn a_broken_connection_connects_again_on_the_next_call() {
        let log = Log::default();
        let slot = Mutex::new(None);
        let broken = |_: &mut Session| -> Result<()> {
            Err(Error::Disconnected(io::Error::from(
                io::ErrorKind::BrokenPipe,
            )))
        };
        let result = with_slot(&slot, connect_to(&Log::default()), broken);
        assert!(matches!(result, Err(Error::Disconnected(_))));
        with_slot(&slot, connect_to(&log), click).unwrap();
        assert_eq!(log.events(), CLICK);
    }

    #[test]
    fn a_panicked_call_leaves_the_session_usable() {
        let log = Log::default();
        let slot = Mutex::new(Some(Session::from_backends(fake::backends(&log))));
        let panicked = thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _held = slot.lock();
                    panic!("a call panics while it holds the session");
                })
                .join()
                .is_err()
        });
        assert!(panicked && slot.is_poisoned());
        with_slot(&slot, never_connect, click).unwrap();
        assert_eq!(log.events(), CLICK);
    }
}
