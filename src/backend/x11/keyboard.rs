use std::iter::Peekable;
use std::str::Chars;
use std::thread;

use super::{Connection, Shared, lock, terminal};
use crate::backend::{Direction, Keyboard, timing};
use crate::proto::keysym;
use crate::proto::x11::modifier::LOCK;
use crate::proto::x11::{self as proto, fake};
use crate::{Combo, Error, Key, Modifier, ProtocolError, Result};

/// Keys through XTEST. A keysym the active layout lacks goes on a spare keycode for as long as
/// it is needed, then the keycode is empty again, as `xdotool type` does. Typing turns Caps Lock
/// off and back on around each character, since the server applies it to every key.
pub(crate) struct X11Keyboard {
    connection: Shared,
    xtest: u8,
    /// The XKEYBOARD opcode, to read the active layout group. Without it, group 1 is assumed.
    xkb: Option<u8>,
    held: Vec<Held>,
    /// The caller's paste combos, by `WM_CLASS` name.
    paste_keys: Vec<(String, Combo)>,
}

/// A key [`Keyboard::key`] pressed, and what its release must undo.
struct Held {
    key: Key,
    keycode: u8,
    /// The Shift keycode pressed for it: `!` is Shift and the `1` key.
    shift: Option<u8>,
    remapped: bool,
}

impl X11Keyboard {
    pub(crate) fn new(
        connection: Shared,
        xtest: u8,
        xkb: Option<u8>,
        paste_keys: Vec<(String, Combo)>,
    ) -> Self {
        Self {
            connection,
            xtest,
            xkb,
            held: Vec::new(),
            paste_keys,
        }
    }
}

/// Switches XKEYBOARD on for this connection. `None` when the server lacks it.
pub(crate) fn enable_xkb(connection: &mut Connection) -> Result<Option<u8>> {
    let Some(opcode) = connection.extension("XKEYBOARD")? else {
        return Ok(None);
    };
    let reply = connection.call(proto::xkb_use_extension(opcode))?;
    Ok(proto::read_xkb_supported(&reply)
        .unwrap_or(false)
        .then_some(opcode))
}

impl Keyboard for X11Keyboard {
    /// A press that fails leaves nothing down: the caller releases only what it pressed.
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        let mut connection = lock(&self.connection);
        let mut keys = Keys {
            connection: &mut connection,
            xtest: self.xtest,
            xkb: self.xkb,
            held: &mut self.held,
        };
        match direction {
            Direction::Press => {
                let pressed = keys.press(key);
                if pressed.is_err() && keys.holds(key) {
                    let released = keys.release(key);
                    return pressed.and(released);
                }
                pressed
            }
            Direction::Release => keys.release(key),
        }
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        let mut connection = lock(&self.connection);
        let typing = Typing {
            xtest: self.xtest,
            caps_lock: caps_lock_on(&mut connection, self.xkb)?,
        };
        type_runs(&mut connection, typing, self.xkb, text)?;
        connection.sync()
    }

    fn paste_combo(&mut self) -> Result<Option<Combo>> {
        terminal::paste_combo(&mut lock(&self.connection), &self.paste_keys)
    }

    /// Without XKEYBOARD, held modifiers look the same as locked ones, so none count as held.
    fn modifiers_held(&mut self) -> Result<bool> {
        let Some(opcode) = self.xkb else {
            return Ok(false);
        };
        let state = xkb_state(&mut lock(&self.connection), opcode)?;
        Ok(state.held & !LOCK != 0)
    }
}

/// How [`Keyboard::type_text`] sends each character.
#[derive(Clone, Copy)]
struct Typing {
    xtest: u8,
    /// The XKEYBOARD opcode, when Caps Lock is on and must be off for each character.
    caps_lock: Option<u8>,
}

/// The XKEYBOARD opcode when Caps Lock is on.
fn caps_lock_on(connection: &mut Connection, xkb: Option<u8>) -> Result<Option<u8>> {
    let Some(opcode) = xkb else {
        return Ok(None);
    };
    let locked = xkb_state(connection, opcode)?.locked & LOCK != 0;
    Ok(locked.then_some(opcode))
}

fn type_runs(
    connection: &mut Connection,
    typing: Typing,
    xkb: Option<u8>,
    text: &str,
) -> Result<()> {
    let keymap = Keymap::fetch(connection, xkb)?;
    let mut chars = text.chars().peekable();
    while let Some(&first) = chars.peek() {
        let (run, remaps) = next_run(&keymap, &mut chars);
        if run.is_empty() {
            return Err(Error::NoKeycode(Key::Char(first)));
        }
        apply(connection, &keymap, &remaps)?;
        let typed = type_run(connection, typing, &keymap, &run, &remaps);
        let keycodes: Vec<u8> = remaps.iter().map(|&(_, keycode)| keycode).collect();
        typed.and(restore(connection, &keymap, &keycodes))?;
    }
    Ok(())
}

fn xkb_state(connection: &mut Connection, opcode: u8) -> Result<proto::XkbState> {
    let reply = connection.call(proto::xkb_get_state(opcode))?;
    proto::read_xkb_state(&reply).ok_or_else(|| {
        Error::Protocol(ProtocolError::new(
            "the X server sent a keyboard state letme cannot read",
        ))
    })
}

/// [`Keyboard::key`]'s state, borrowed for one call.
struct Keys<'a> {
    connection: &'a mut Connection,
    xtest: u8,
    xkb: Option<u8>,
    held: &'a mut Vec<Held>,
}

impl Keys<'_> {
    /// Counts the key as held before its events go out, so a failure halfway is undone.
    fn press(&mut self, key: Key) -> Result<()> {
        let keymap = Keymap::fetch(self.connection, self.xkb)?;
        let keysym = keysym::keysym(key);
        let found = keymap.find_any(keysym::keysyms(key));
        let (keycode, needs_shift, remapped) = if let Some((keycode, shifted)) = found {
            (keycode, shifted, false)
        } else {
            let keycode = keymap.spares().next().ok_or(Error::NoKeycode(key))?;
            apply(self.connection, &keymap, &[(keysym, keycode)])?;
            (keycode, false, true)
        };
        let shift_held = self.holds(Key::Modifier(Modifier::Shift));
        let shift = if needs_shift && !shift_held {
            keymap.find(keysym::SHIFT).map(|(shift, _)| shift)
        } else {
            None
        };
        self.held.push(Held {
            key,
            keycode,
            shift,
            remapped,
        });
        if let Some(shift) = shift {
            send_key(self.connection, self.xtest, fake::KEY_PRESS, shift)?;
        }
        send_key(self.connection, self.xtest, fake::KEY_PRESS, keycode)?;
        self.connection.sync()
    }

    /// Releases the keycode the press used, whatever the keymap says now. A key that `letme`
    /// did not press is released on the keycode the keymap gives it.
    fn release(&mut self, key: Key) -> Result<()> {
        let Some(index) = self.held.iter().rposition(|held| held.key == key) else {
            let keymap = Keymap::fetch(self.connection, self.xkb)?;
            let (keycode, _) = keymap
                .find_any(keysym::keysyms(key))
                .ok_or(Error::NoKeycode(key))?;
            send_key(self.connection, self.xtest, fake::KEY_RELEASE, keycode)?;
            return self.connection.sync();
        };
        let held = self.held.remove(index);
        send_key(self.connection, self.xtest, fake::KEY_RELEASE, held.keycode)?;
        if let Some(shift) = held.shift {
            send_key(self.connection, self.xtest, fake::KEY_RELEASE, shift)?;
        }
        if held.remapped {
            let keymap = Keymap::fetch(self.connection, self.xkb)?;
            restore(self.connection, &keymap, &[held.keycode])?;
        }
        self.connection.sync()
    }

    fn holds(&self, key: Key) -> bool {
        self.held.iter().any(|held| held.key == key)
    }
}

/// The longest run of characters whose missing keysyms fit on the spare keycodes, and which
/// spare keycode each missing keysym goes on.
fn next_run(keymap: &Keymap, chars: &mut Peekable<Chars<'_>>) -> (Vec<char>, Vec<(u32, u8)>) {
    let mut spares = keymap.spares();
    let mut run = Vec::new();
    let mut remaps: Vec<(u32, u8)> = Vec::new();
    while let Some(&char) = chars.peek() {
        let keysym = keysym::char_keysym(char);
        let missing = keymap.find_any(keysym::char_keysyms(char)).is_none();
        if missing && !remaps.iter().any(|&(mapped, _)| mapped == keysym) {
            let Some(keycode) = spares.next() else {
                break;
            };
            remaps.push((keysym, keycode));
        }
        run.push(char);
        chars.next();
    }
    (run, remaps)
}

fn type_run(
    connection: &mut Connection,
    typing: Typing,
    keymap: &Keymap,
    run: &[char],
    remaps: &[(u32, u8)],
) -> Result<()> {
    let shift = keymap.find(keysym::SHIFT).map(|(keycode, _)| keycode);
    for &char in run {
        let keysym = keysym::char_keysym(char);
        let remapped = remaps.iter().find(|&&(mapped, _)| mapped == keysym);
        let (keycode, shifted) = match (keymap.find_any(keysym::char_keysyms(char)), remapped) {
            (Some(found), _) => found,
            (None, Some(&(_, keycode))) => (keycode, false),
            (None, None) => return Err(Error::NoKeycode(Key::Char(char))),
        };
        let shift = if shifted { shift } else { None };
        connection.send_together(character(typing, keycode, shift))?;
        connection.sync()?;
    }
    Ok(())
}

/// One character's requests, for one write. The X server drops what it has not carried out once
/// it notices that `letme` is gone, which it checks between turns; a turn ends when no whole
/// request is left, or after a few milliseconds. With one write per character, and a wait for the
/// server after each, a process that a signal ends leaves Caps Lock on and no key down.
fn character(typing: Typing, keycode: u8, shift: Option<u8>) -> Vec<Option<Vec<u8>>> {
    let key = |kind, code| proto::fake_input(typing.xtest, kind, code, 0, 0);
    let mut requests = Vec::new();
    if let Some(opcode) = typing.caps_lock {
        requests.push(proto::xkb_lock_modifiers(opcode, LOCK, 0));
    }
    if let Some(shift) = shift {
        requests.push(key(fake::KEY_PRESS, shift));
    }
    requests.push(key(fake::KEY_PRESS, keycode));
    requests.push(key(fake::KEY_RELEASE, keycode));
    if let Some(shift) = shift {
        requests.push(key(fake::KEY_RELEASE, shift));
    }
    if let Some(opcode) = typing.caps_lock {
        requests.push(proto::xkb_lock_modifiers(opcode, LOCK, LOCK));
    }
    requests
}

fn send_key(connection: &mut Connection, xtest: u8, kind: u8, keycode: u8) -> Result<()> {
    connection
        .send(proto::fake_input(xtest, kind, keycode, 0, 0))
        .map(|_| ())
}

/// Puts each keysym on its keycode, in every column, so that any group and Shift state types it.
fn apply(connection: &mut Connection, keymap: &Keymap, remaps: &[(u32, u8)]) -> Result<()> {
    if remaps.is_empty() {
        return Ok(());
    }
    for &(keysym, keycode) in remaps {
        let levels = vec![keysym; usize::from(keymap.per_keycode)];
        connection.send(proto::change_keyboard_mapping(keycode, &levels))?;
    }
    connection.sync()?;
    thread::sleep(timing::REMAP_APPLY);
    Ok(())
}

/// Empties the keycodes again, after the apps had time to read them.
fn restore(connection: &mut Connection, keymap: &Keymap, keycodes: &[u8]) -> Result<()> {
    if keycodes.is_empty() {
        return Ok(());
    }
    connection.sync()?;
    thread::sleep(timing::REMAP_SETTLE);
    let empty = vec![proto::NO_SYMBOL; usize::from(keymap.per_keycode)];
    for &keycode in keycodes {
        connection.send(proto::change_keyboard_mapping(keycode, &empty))?;
    }
    Ok(())
}

/// The keymap as the server has it now, with the active layout group. Fetched for every call,
/// so a layout switch between calls is seen.
struct Keymap {
    min_keycode: u8,
    per_keycode: u8,
    keysyms: Vec<u32>,
    /// The first column of the active group, or `None` when it is unknown.
    columns: Option<usize>,
}

impl Keymap {
    fn fetch(connection: &mut Connection, xkb: Option<u8>) -> Result<Self> {
        let (min, max) = connection.keycodes();
        let count = max.saturating_sub(min).saturating_add(1);
        let reply = connection.call(proto::get_keyboard_mapping(min, count))?;
        let keymap = proto::read_keymap(&reply).ok_or_else(|| {
            Error::Protocol(ProtocolError::new(
                "the X server sent a keymap letme cannot read",
            ))
        })?;
        let group = match xkb {
            Some(opcode) => {
                let state = connection.call(proto::xkb_get_state(opcode))?;
                proto::read_xkb_state(&state).map(|state| state.group)
            }
            None => Some(0),
        };
        Ok(Self {
            min_keycode: min,
            per_keycode: keymap.per_keycode,
            keysyms: keymap.keysyms,
            columns: group.and_then(group_columns),
        })
    }

    fn keycodes(&self) -> impl Iterator<Item = (u8, &[u32])> {
        let per_keycode = usize::from(self.per_keycode).max(1);
        let codes = self.min_keycode..=u8::MAX;
        codes.zip(self.keysyms.chunks(per_keycode))
    }

    /// The keycode that types `keysym` in the active group, and whether it needs Shift. Levels
    /// past Shift need `AltGr`, which `letme` does not press: such keysyms count as missing.
    fn find(&self, keysym: u32) -> Option<(u8, bool)> {
        let first = self.columns?;
        let in_column = |column: usize| {
            self.keycodes()
                .find(|(_, levels)| levels.get(column) == Some(&keysym))
                .map(|(keycode, _)| keycode)
        };
        in_column(first)
            .map(|keycode| (keycode, false))
            .or_else(|| in_column(first.saturating_add(1)).map(|keycode| (keycode, true)))
    }

    /// The first of `keysyms` the active group has, as [`Keymap::find`] gives it.
    fn find_any(&self, keysyms: impl IntoIterator<Item = u32>) -> Option<(u8, bool)> {
        keysyms.into_iter().find_map(|keysym| self.find(keysym))
    }

    /// The keycodes with no keysym, highest first: low keycodes are the ones keyboards use.
    fn spares(&self) -> impl Iterator<Item = u8> {
        let free: Vec<u8> = self
            .keycodes()
            .filter(|(_, levels)| levels.iter().all(|&keysym| keysym == proto::NO_SYMBOL))
            .map(|(keycode, _)| keycode)
            .collect();
        free.into_iter().rev()
    }
}

/// The core keymap lists group 1's two levels in columns 0 and 1, and group 2's in 2 and 3.
/// Groups 3 and 4 come after level 3 and 4 columns whose number varies, so they are unknown,
/// and every keysym goes on a spare keycode then.
fn group_columns(group: u8) -> Option<usize> {
    match group {
        0 => Some(0),
        1 => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, Atoms, Request};
    use super::*;

    const A: u32 = 0x61;
    const UPPER_A: u32 = 0x41;
    const B: u32 = 0x62;
    const E_ACUTE: u32 = 0xe9;
    const O_UMLAUT: u32 = 0xf6;

    /// Keycodes 8 to 11: `a A`, `b`, then two empty ones.
    fn keymap() -> Keymap {
        Keymap {
            min_keycode: 8,
            per_keycode: 2,
            keysyms: vec![A, UPPER_A, B, 0, 0, 0, 0, 0],
            columns: Some(0),
        }
    }

    #[test]
    fn finds_a_keysym_and_whether_it_needs_shift() {
        assert_eq!(keymap().find(A), Some((8, false)));
        assert_eq!(keymap().find(UPPER_A), Some((8, true)));
        assert_eq!(keymap().find(E_ACUTE), None);
    }

    #[test]
    fn the_second_group_reads_its_own_columns() {
        const CYRILLIC_EF: u32 = 0x6c6;
        let keymap = Keymap {
            min_keycode: 8,
            per_keycode: 4,
            keysyms: vec![A, UPPER_A, CYRILLIC_EF, 0, 0, 0, 0, 0],
            columns: group_columns(1),
        };
        assert_eq!(keymap.find(CYRILLIC_EF), Some((8, false)));
        assert_eq!(keymap.find(A), None);
    }

    #[test]
    fn an_unknown_group_finds_nothing_so_every_key_is_remapped() {
        let keymap = Keymap {
            columns: group_columns(2),
            ..keymap()
        };
        assert_eq!(keymap.find(A), None);
    }

    #[test]
    fn spare_keycodes_come_highest_first() {
        assert_eq!(keymap().spares().collect::<Vec<_>>(), [11, 10]);
    }

    #[test]
    fn a_run_ends_when_the_spare_keycodes_run_out() {
        let keymap = Keymap {
            keysyms: vec![A, UPPER_A, B, 0, 0, 0],
            ..keymap()
        };
        let mut chars = "aébéböa".chars().peekable();
        let (first, first_remaps) = next_run(&keymap, &mut chars);
        assert_eq!(first.iter().collect::<String>(), "aébéb");
        assert_eq!(first_remaps, [(E_ACUTE, 10)]);
        let (second, second_remaps) = next_run(&keymap, &mut chars);
        assert_eq!(second.iter().collect::<String>(), "öa");
        assert_eq!(second_remaps, [(O_UMLAUT, 10)]);
    }

    const XTEST: u8 = 140;
    const GET_INPUT_FOCUS: u8 = 43;
    const GET_KEYBOARD_MAPPING: u8 = 101;
    const ONE: u32 = 0x31;
    const EXCLAM: u32 = 0x21;

    /// The keys a server was sent, as (event kind, keycode).
    type Sent = Arc<Mutex<Vec<(u8, u8)>>>;

    /// The keyboard of a server whose keymap the closure gives, from the number of keys sent so
    /// far.
    fn keyboard(keymap: impl Fn(usize) -> Vec<u32> + Send + 'static) -> (X11Keyboard, Sent) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&sent);
        let answer = move |request: &Request, _: &mut Atoms| match request.opcode {
            XTEST => {
                log.lock().unwrap().push((request.body[0], request.body[1]));
                Vec::new()
            }
            GET_KEYBOARD_MAPPING => {
                let mut keysyms = keymap(log.lock().unwrap().len());
                keysyms.resize(248 * 2, proto::NO_SYMBOL);
                let bytes = fake_server::words(&keysyms);
                fake_server::reply(request.sequence, 2, &[], &bytes)
            }
            GET_INPUT_FOCUS => fake_server::reply(request.sequence, 0, &[], &[]),
            _ => Vec::new(),
        };
        let connection = fake_server::serve(answer);
        let keyboard = X11Keyboard::new(Arc::new(Mutex::new(connection)), XTEST, None, Vec::new());
        (keyboard, sent)
    }

    #[test]
    fn a_key_is_released_on_the_keycode_it_was_pressed_on() {
        let (mut keyboard, sent) = keyboard(|keys_sent| {
            if keys_sent == 0 {
                vec![A, UPPER_A]
            } else {
                vec![0, 0, A, UPPER_A]
            }
        });
        keyboard.key(Key::Char('a'), Direction::Press).unwrap();
        keyboard.key(Key::Char('a'), Direction::Release).unwrap();
        let expected = [(fake::KEY_PRESS, 8), (fake::KEY_RELEASE, 8)];
        assert_eq!(*sent.lock().unwrap(), expected);
    }

    #[test]
    fn a_character_the_layout_names_by_its_older_keysym_is_typed_on_its_key() {
        const CYRILLIC_EF: u32 = 0x6c6;
        let (mut keyboard, sent) = keyboard(|_| vec![CYRILLIC_EF, 0]);
        keyboard.type_text("ф").unwrap();
        let expected = [(fake::KEY_PRESS, 8), (fake::KEY_RELEASE, 8)];
        assert_eq!(*sent.lock().unwrap(), expected);
    }

    const XKB: u8 = 135;

    /// The requests, by sequence number, after which a signal could leave Caps Lock off: the
    /// client had sent nothing more while it was off, or it unlocked it a second time before the
    /// server answered a request.
    type AtRisk = Arc<Mutex<Vec<u16>>>;

    /// What a server with XKEYBOARD was sent: keys as (event kind, keycode), and lock changes as
    /// (0, the modifiers locked).
    fn keyboard_with_xkb(held: u8, locked: u8) -> (X11Keyboard, Sent, AtRisk) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&sent);
        let at_risk = Arc::new(Mutex::new(Vec::new()));
        let at_risk_log = Arc::clone(&at_risk);
        let mut caps_lock = locked & LOCK != 0;
        let mut unlocks_unanswered: u32 = 0;
        let answer = move |request: &Request, _: &mut Atoms| {
            let lock_change =
                (request.opcode, request.data) == (XKB, 5) && request.body[2] & LOCK != 0;
            if lock_change {
                caps_lock = request.body[3] & LOCK != 0;
            }
            if lock_change && !caps_lock {
                unlocks_unanswered = unlocks_unanswered.saturating_add(1);
            }
            if (!caps_lock && request.last_sent) || unlocks_unanswered > 1 {
                at_risk_log.lock().unwrap().push(request.sequence);
            }
            let answer = xkb_answer(request, held, locked, &log);
            if !answer.is_empty() {
                unlocks_unanswered = 0;
            }
            answer
        };
        let connection = fake_server::serve(answer);
        let keyboard = X11Keyboard::new(
            Arc::new(Mutex::new(connection)),
            XTEST,
            Some(XKB),
            Vec::new(),
        );
        (keyboard, sent, at_risk)
    }

    fn xkb_answer(request: &Request, held: u8, locked: u8, log: &Sent) -> Vec<u8> {
        match (request.opcode, request.data) {
            (XTEST, _) => {
                log.lock().unwrap().push((request.body[0], request.body[1]));
                Vec::new()
            }
            (XKB, 4) => {
                let mut fields = vec![0; 24];
                (fields[1], fields[3]) = (held, locked);
                fake_server::reply(request.sequence, 0, &fields, &[])
            }
            (XKB, 5) => {
                log.lock().unwrap().push((0, request.body[3]));
                Vec::new()
            }
            (GET_KEYBOARD_MAPPING, _) => {
                let mut keysyms = vec![A, UPPER_A];
                keysyms.resize(248 * 2, proto::NO_SYMBOL);
                let bytes = fake_server::words(&keysyms);
                fake_server::reply(request.sequence, 2, &[], &bytes)
            }
            (GET_INPUT_FOCUS, _) => fake_server::reply(request.sequence, 0, &[], &[]),
            _ => Vec::new(),
        }
    }

    #[test]
    fn typing_turns_caps_lock_off_and_on_again() {
        let (mut keyboard, sent, _) = keyboard_with_xkb(0, LOCK);
        keyboard.type_text("a").unwrap();
        let expected = [
            (0, 0),
            (fake::KEY_PRESS, 8),
            (fake::KEY_RELEASE, 8),
            (0, LOCK),
        ];
        assert_eq!(*sent.lock().unwrap(), expected);
    }

    /// A signal can end `letme` at any moment. The X server then carries out the requests it
    /// has until its turn with `letme` ends, and drops the rest; a turn ends when no whole request
    /// is left, or after a few milliseconds of requests from a client that ran ahead. `é` is not
    /// in the keymap, so it waits for the keymap change too.
    #[test]
    fn a_type_ended_at_any_moment_leaves_caps_lock_on() {
        let (mut keyboard, _, at_risk) = keyboard_with_xkb(0, LOCK);
        keyboard.type_text("aaé").unwrap();
        assert_eq!(*at_risk.lock().unwrap(), []);
    }

    #[test]
    fn typing_leaves_caps_lock_alone_when_it_is_off() {
        let (mut keyboard, sent, _) = keyboard_with_xkb(0, 0);
        keyboard.type_text("a").unwrap();
        let expected = [(fake::KEY_PRESS, 8), (fake::KEY_RELEASE, 8)];
        assert_eq!(*sent.lock().unwrap(), expected);
    }

    #[test]
    fn a_held_modifier_counts_and_caps_lock_does_not() {
        const MOD4: u8 = 0x40;
        assert!(keyboard_with_xkb(MOD4, 0).0.modifiers_held().unwrap());
        assert!(!keyboard_with_xkb(LOCK, LOCK).0.modifiers_held().unwrap());
    }

    #[test]
    fn a_shifted_character_is_pressed_with_shift() {
        let (mut keyboard, sent) = keyboard(|_| vec![ONE, EXCLAM, keysym::SHIFT, 0]);
        keyboard.key(Key::Char('!'), Direction::Press).unwrap();
        keyboard.key(Key::Char('!'), Direction::Release).unwrap();
        let expected = [
            (fake::KEY_PRESS, 9),
            (fake::KEY_PRESS, 8),
            (fake::KEY_RELEASE, 8),
            (fake::KEY_RELEASE, 9),
        ];
        assert_eq!(*sent.lock().unwrap(), expected);
    }
}
