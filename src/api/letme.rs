use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::{
    Button, Capability, Content, Error, Insert, IntoCombo, Options, Result, Session, Window,
};

/// Every `letme` function, on one session per process. The first call connects, and all threads
/// share the session. `LetMe` has no values: call its functions, or use a [`Session`] of your own.
///
/// Calls run one at a time, in the order they get the session. The first input call on GNOME or
/// KDE can wait up to [`Options::portal_dialog`] for the user to answer the portal's dialog, and
/// other calls wait for it; [`LetMe::can`] does not, once the session has connected.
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

static GLOBAL: Global = Global::new();

impl LetMe {
    /// The options the session connects with, in place of [`Options::from_env`].
    ///
    /// # Errors
    ///
    /// [`Error::AlreadyConnected`] once a call has connected the session.
    pub fn configure(options: Options) -> Result<()> {
        GLOBAL.configure(options)
    }

    /// Answers at once from what the session offered when it connected, even while another
    /// thread's call holds the session. Before the session connects, it connects it, and waits
    /// only for another thread that is connecting it.
    pub fn can(capability: Capability) -> Result<bool> {
        let offers = GLOBAL.connected(&Session::connect_with)?;
        Ok(offers & bit(capability) != 0)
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

    /// Replaces the clipboard with `text` and presses the keys that paste: Ctrl+V, Cmd+V on
    /// macOS, and Ctrl+Shift+V in a terminal on X11. On X11 and Wayland it returns once the app
    /// has read the text.
    pub fn paste(text: &str) -> Result<()> {
        with_session(|me| me.paste(text))
    }

    /// [`LetMe::paste`] with other keys, such as `"ctrl+shift+v"` for a terminal on Wayland,
    /// where `letme` cannot tell what the focused window is.
    pub fn paste_with(text: &str, combo: impl IntoCombo) -> Result<()> {
        with_session(|me| me.paste_with(text, combo))
    }

    /// Types `text` when it is short, on one line, and the keyboard can type every character of
    /// it. Otherwise it pastes `text`, then puts back what the clipboard held.
    pub fn insert(text: &str) -> Result<()> {
        with_session(|me| me.insert(text))
    }

    /// Puts `text` in as `how` says. [`Insert::Auto`] is [`LetMe::insert`].
    pub fn insert_with(text: &str, how: Insert) -> Result<()> {
        with_session(|me| me.insert_with(text, how))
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

    /// Empties the clipboard and keeps the session, which on GNOME holds the permission the
    /// portal gave. A clipboard manager may have kept a copy of what was there.
    pub fn clear_clipboard() -> Result<()> {
        with_session(Session::clear_clipboard)
    }

    /// Returns once another program owns the clipboard, or [`LetMe::clear_clipboard`] emptied
    /// it. On X11 and Wayland the process that copied serves the clipboard, so what
    /// [`LetMe::copy`], [`LetMe::paste`] and [`LetMe::insert`] put there goes when the process
    /// ends: call this last to keep it. On Windows and macOS the system keeps the clipboard, and
    /// this returns at once.
    pub fn keep_clipboard() -> Result<()> {
        if let Some(keeper) = with_session(Session::keeper)? {
            keeper(None);
        }
        Ok(())
    }

    /// [`LetMe::keep_clipboard`] for at most `timeout`. `true` once `letme` no longer has to keep
    /// the clipboard, at once on Windows and macOS. `false` when `timeout` passed while `letme`
    /// still serves it; a later call waits again.
    pub fn keep_clipboard_for(timeout: Duration) -> Result<bool> {
        let keeper = with_session(Session::keeper)?;
        Ok(keeper.is_none_or(|keeper| keeper(Some(timeout))))
    }
}

fn with_session<T>(action: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    GLOBAL.with(&Session::connect_with, action)
}

/// The global session. A call holds `session` while it runs, so calls run one at a time. A
/// connect holds `connecting`, then `session` to put the new session there; nothing takes them
/// in the other order. `offers` changes only while `session` is held.
struct Global {
    session: Mutex<Option<Session>>,
    connecting: Mutex<Connecting>,
    /// [`UNKNOWN`] while no session is connected, else [`KNOWN`] and a bit per capability the
    /// session offers.
    offers: AtomicU8,
}

struct Connecting {
    /// What [`LetMe::configure`] set; `None` connects with [`Options::from_env`].
    options: Option<Options>,
    connected: bool,
}

const UNKNOWN: u8 = 0;
const KNOWN: u8 = 1;
const CAPABILITIES: [Capability; 4] = [
    Capability::Keyboard,
    Capability::Pointer,
    Capability::Focus,
    Capability::Clipboard,
];

fn bit(capability: Capability) -> u8 {
    match capability {
        Capability::Keyboard => 1 << 1,
        Capability::Pointer => 1 << 2,
        Capability::Focus => 1 << 3,
        Capability::Clipboard => 1 << 4,
    }
}

type Connect<'a> = dyn Fn(&Options) -> Result<Session> + Sync + 'a;

impl Global {
    const fn new() -> Self {
        Self {
            session: Mutex::new(None),
            connecting: Mutex::new(Connecting {
                options: None,
                connected: false,
            }),
            offers: AtomicU8::new(UNKNOWN),
        }
    }

    fn configure(&self, options: Options) -> Result<()> {
        let mut connecting = locked(&self.connecting);
        if connecting.connected {
            return Err(Error::AlreadyConnected);
        }
        connecting.options = Some(options);
        Ok(())
    }

    /// A panic in another call leaves the session usable: every call either finishes or releases
    /// what it pressed. A session that broke since [`Global::connected`] connects again.
    fn with<T>(
        &self,
        connect: &Connect<'_>,
        action: impl FnOnce(&mut Session) -> Result<T>,
    ) -> Result<T> {
        loop {
            self.connected(connect)?;
            let mut slot = locked(&self.session);
            let Some(session) = slot.as_mut() else {
                continue;
            };
            let result = action(session);
            if matches!(result, Err(Error::Disconnected(_))) {
                *slot = None;
                self.offers.store(UNKNOWN, Ordering::Release);
            }
            return result;
        }
    }

    /// What the session offers. Without a session it connects one, then takes `session` only to
    /// put it there: while no session is connected, no call holds `session` for long.
    fn connected(&self, connect: &Connect<'_>) -> Result<u8> {
        let mut connecting = locked(&self.connecting);
        let known = self.offers.load(Ordering::Acquire);
        if known != UNKNOWN {
            return Ok(known);
        }
        let session = match &connecting.options {
            Some(options) => connect(options)?,
            None => connect(&Options::from_env())?,
        };
        connecting.connected = true;
        let offers = CAPABILITIES
            .into_iter()
            .filter(|&capability| session.can(capability))
            .fold(KNOWN, |offers, capability| offers | bit(capability));
        let mut slot = locked(&self.session);
        *slot = Some(session);
        self.offers.store(offers, Ordering::Release);
        Ok(offers)
    }
}

/// A poisoned lock is a caller's panic, and what it guards stays whole: see [`Global::with`].
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::{Barrier, mpsc};
    use std::{io, thread};

    use super::*;
    use crate::backend::fake::{self, Event, Log};
    use crate::backend::timing;

    fn connect_to(log: &Log) -> impl Fn(&Options) -> Result<Session> + Sync + use<> {
        let log = log.clone();
        move |_: &Options| Ok(Session::from_backends(fake::backends(&log)))
    }

    fn never_connect(_: &Options) -> Result<Session> {
        Err(Error::Unsupported(Capability::Keyboard))
    }

    fn click(me: &mut Session) -> Result<()> {
        me.click(Button::Left)
    }

    const CLICK: [Event; 2] = [Event::Press(Button::Left), Event::Release(Button::Left)];

    #[test]
    fn the_first_call_connects_and_later_calls_reuse_the_session() {
        let log = Log::default();
        let global = Global::new();
        global.with(&connect_to(&log), click).unwrap();
        global.with(&never_connect, click).unwrap();
        assert_eq!(log.events(), [CLICK, CLICK].concat());
    }

    #[test]
    fn a_failed_connect_is_tried_again_on_the_next_call() {
        let log = Log::default();
        let global = Global::new();
        let refused = |_: &Options| Err(Error::Unsupported(Capability::Pointer));
        let result = global.with(&refused, click);
        assert!(matches!(
            result,
            Err(Error::Unsupported(Capability::Pointer))
        ));
        global.with(&connect_to(&log), click).unwrap();
        assert_eq!(log.events(), CLICK);
    }

    #[test]
    fn a_broken_connection_connects_again_on_the_next_call() {
        let log = Log::default();
        let global = Global::new();
        let broken = |_: &mut Session| -> Result<()> {
            Err(Error::Disconnected(io::Error::from(
                io::ErrorKind::BrokenPipe,
            )))
        };
        let result = global.with(&connect_to(&Log::default()), broken);
        assert!(matches!(result, Err(Error::Disconnected(_))));
        global.with(&connect_to(&log), click).unwrap();
        assert_eq!(log.events(), CLICK);
    }

    #[test]
    fn a_panicked_call_leaves_the_session_usable() {
        let log = Log::default();
        let global = Global::new();
        global.with(&connect_to(&log), |_| Ok(())).unwrap();
        let panicked = thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _held = global.session.lock();
                    panic!("a call panics while it holds the session");
                })
                .join()
                .is_err()
        });
        assert!(panicked && global.session.is_poisoned());
        global.with(&never_connect, click).unwrap();
        assert_eq!(log.events(), CLICK);
    }

    #[test]
    fn the_session_connects_with_the_configured_options() {
        let global = Global::new();
        global
            .configure(Options::default().app_name("notes-sync"))
            .unwrap();
        let seen = Mutex::new(String::new());
        let recording = |options: &Options| {
            seen.lock().unwrap().clone_from(&options.app_name);
            Ok(Session::from_backends(fake::backends(&Log::default())))
        };
        global.with(&recording, click).unwrap();
        assert_eq!(*seen.lock().unwrap(), "notes-sync");
    }

    #[test]
    fn configure_after_the_session_connected_is_an_error() {
        let global = Global::new();
        global.configure(Options::default()).unwrap();
        global.with(&connect_to(&Log::default()), click).unwrap();
        let result = global.configure(Options::default());
        assert!(matches!(result, Err(Error::AlreadyConnected)), "{result:?}");
    }

    #[test]
    fn configure_is_still_open_after_a_failed_connect() {
        let global = Global::new();
        assert!(global.with(&never_connect, click).is_err());
        global.configure(Options::default()).unwrap();
    }

    /// `can` from another thread, given [`timing::CAN_ANSWER`] to answer.
    fn can_from_another_thread<'scope>(
        scope: &'scope thread::Scope<'scope, '_>,
        global: &'scope Global,
        connect: &'scope Connect<'scope>,
    ) -> mpsc::Receiver<Result<bool>> {
        let (answer, answered) = mpsc::channel();
        scope.spawn(move || {
            let offers = global.connected(connect);
            let _gone = answer.send(offers.map(|offers| offers & bit(Capability::Focus) != 0));
        });
        answered
    }

    #[test]
    fn can_answers_while_another_thread_holds_a_long_call() {
        let global = Global::new();
        let connect = connect_to(&Log::default());
        let in_call = Barrier::new(2);
        let end_call = Barrier::new(2);
        let long_call = |_: &mut Session| {
            in_call.wait();
            end_call.wait();
            Ok(())
        };
        let answer = thread::scope(|scope| {
            scope.spawn(|| global.with(&connect, long_call));
            in_call.wait();
            let answered = can_from_another_thread(scope, &global, &connect);
            let answer = answered.recv_timeout(timing::CAN_ANSWER);
            end_call.wait();
            answer
        });
        assert!(matches!(answer, Ok(Ok(true))), "{answer:?}");
    }

    #[test]
    fn can_waits_for_a_connect_in_progress_but_not_for_the_call_after_it() {
        let global = Global::new();
        let log = Log::default();
        let in_connect = Barrier::new(2);
        let end_connect = Barrier::new(2);
        let end_call = Barrier::new(2);
        let slow = |_: &Options| {
            in_connect.wait();
            end_connect.wait();
            Ok(Session::from_backends(fake::backends(&log)))
        };
        let call = |_: &mut Session| {
            end_call.wait();
            Ok(())
        };
        let answer = thread::scope(|scope| {
            scope.spawn(|| global.with(&slow, call));
            in_connect.wait();
            let answered = can_from_another_thread(scope, &global, &never_connect);
            end_connect.wait();
            let answer = answered.recv_timeout(timing::CAN_ANSWER);
            end_call.wait();
            answer
        });
        assert!(matches!(answer, Ok(Ok(true))), "{answer:?}");
    }
}
