use letme_sys::{Layout, LayoutKey, Stroke};

use super::{not_sent, reachable};
use crate::backend::{Direction, Keyboard};
use crate::{Error, FunctionKey, Key, Modifier, Named, Result};

type Event = (Stroke, letme_sys::Direction);

/// The keys `modifiers_held` asks about: `VK_SHIFT`, `VK_CONTROL`, `VK_MENU` (Alt) and both
/// Windows keys.
const MODIFIER_KEYS: [u16; 5] = [0x10, 0x11, 0x12, 0x5B, 0x5C];

/// The virtual keys `letme` sends that need the extended flag: Page Up, Page Down, End, Home, the
/// arrows, Insert, Delete and the left Windows key. Without it, Windows reads them as the keys of
/// the number pad.
const EXTENDED_KEYS: [u16; 11] = [
    0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28, 0x2D, 0x2E, 0x5B,
];

/// Keys through `SendInput`. [`Keyboard::type_text`] sends text as Unicode packets, which type any
/// character on any layout, and a carriage return as Enter. [`Keyboard::key`] presses the key the
/// foreground window's layout types the character with, adding the Shift, Ctrl and Alt it needs.
/// In a shortcut (Ctrl, Alt or the Windows key held), a Latin letter or a digit is its virtual key
/// instead, which apps read as that letter on every layout, so Ctrl+V pastes on a Cyrillic one.
/// A character the layout lacks goes as a Unicode packet, which types it; in a shortcut it is
/// [`Error::NoKeycode`], since apps match shortcuts on keys and a packet is none.
#[derive(Default)]
pub(crate) struct WindowsKeyboard {
    held: Vec<Held>,
}

/// A key [`Keyboard::key`] pressed, and what its release sends.
struct Held {
    key: Key,
    strokes: Vec<Stroke>,
    /// The modifiers pressed for the key alone: Shift for `!`, Ctrl and Alt for `@` on a German
    /// layout.
    modifiers: Vec<Stroke>,
}

/// What a key is on the layout: its strokes and the modifiers they need.
struct Plan {
    strokes: Vec<Stroke>,
    modifiers: Vec<Modifier>,
}

impl Keyboard for WindowsKeyboard {
    fn key(&mut self, key: Key, direction: Direction) -> Result<()> {
        let target = letme_sys::foreground_window();
        let send = |events: &[Event]| {
            letme_sys::send_keys(events).map_err(|error| not_sent(error, target))
        };
        let layout = Layout::foreground();
        match direction {
            Direction::Press => {
                reachable(target)?;
                self.press(key, layout, send)
            }
            Direction::Release => self.release(key, layout, send),
        }
    }

    fn type_text(&mut self, text: &str) -> Result<()> {
        let target = letme_sys::foreground_window();
        reachable(target)?;
        let events = text_events(text, Layout::foreground());
        letme_sys::send_keys(&events).map_err(|error| not_sent(error, target))
    }

    fn modifiers_held(&mut self) -> Result<bool> {
        Ok(MODIFIER_KEYS.into_iter().any(letme_sys::key_is_down))
    }
}

impl WindowsKeyboard {
    /// A press that fails leaves nothing down: the caller releases only what it pressed.
    fn press(
        &mut self,
        key: Key,
        layout: Layout,
        mut send: impl FnMut(&[Event]) -> Result<()>,
    ) -> Result<()> {
        let plan = self.plan(key, layout)?;
        let modifiers = plan
            .modifiers
            .into_iter()
            .filter(|&modifier| !self.holds(Key::Modifier(modifier)))
            .map(|modifier| virtual_stroke(modifier_code(modifier), layout))
            .collect();
        let held = Held {
            key,
            strokes: plan.strokes,
            modifiers,
        };
        if let Err(error) = send(&held.events(Direction::Press)) {
            let _undone = send(&held.events(Direction::Release));
            return Err(error);
        }
        self.held.push(held);
        Ok(())
    }

    /// Releases the strokes the press sent, whatever the layout or the shortcut says now. A key
    /// that `letme` did not press is released as the layout has it.
    fn release(
        &mut self,
        key: Key,
        layout: Layout,
        mut send: impl FnMut(&[Event]) -> Result<()>,
    ) -> Result<()> {
        let held = match self.held.iter().rposition(|held| held.key == key) {
            Some(index) => self.held.remove(index),
            None => Held {
                key,
                strokes: self.plan(key, layout)?.strokes,
                modifiers: Vec::new(),
            },
        };
        send(&held.events(Direction::Release))
    }

    fn plan(&self, key: Key, layout: Layout) -> Result<Plan> {
        let virtual_key = |code| Plan {
            strokes: vec![virtual_stroke(code, layout)],
            modifiers: Vec::new(),
        };
        match key {
            Key::Modifier(modifier) => Ok(virtual_key(modifier_code(modifier))),
            Key::Named(named) => named_code(named)
                .map(virtual_key)
                .ok_or(Error::NoKeycode(key)),
            Key::Char(character) => self
                .character_plan(character, layout)
                .ok_or(Error::NoKeycode(key)),
        }
    }

    fn character_plan(&self, character: char, layout: Layout) -> Option<Plan> {
        let shortcut = self.in_shortcut();
        let letter = if shortcut {
            shortcut_key(character)
        } else {
            None
        };
        if let Some((code, shift)) = letter {
            return Some(Plan {
                strokes: vec![virtual_stroke(code, layout)],
                modifiers: shift.then_some(Modifier::Shift).into_iter().collect(),
            });
        }
        if let Some(found) = layout.key_for(character) {
            return Some(Plan {
                strokes: vec![virtual_stroke(found.code, layout)],
                modifiers: layout_modifiers(found),
            });
        }
        (!shortcut).then(|| Plan {
            strokes: unicode_strokes(character),
            modifiers: Vec::new(),
        })
    }

    fn in_shortcut(&self) -> bool {
        self.held.iter().any(|held| {
            matches!(
                held.key,
                Key::Modifier(Modifier::Control | Modifier::Alt | Modifier::Super)
            )
        })
    }

    fn holds(&self, key: Key) -> bool {
        self.held.iter().any(|held| held.key == key)
    }
}

impl Held {
    fn events(&self, direction: Direction) -> Vec<Event> {
        let to = super::direction(direction);
        let mut events = Vec::new();
        match direction {
            Direction::Press => {
                events.extend(self.modifiers.iter().map(|&stroke| (stroke, to)));
                events.extend(self.strokes.iter().map(|&stroke| (stroke, to)));
            }
            Direction::Release => {
                events.extend(self.strokes.iter().map(|&stroke| (stroke, to)));
                events.extend(self.modifiers.iter().rev().map(|&stroke| (stroke, to)));
            }
        }
        events
    }
}

/// Each character of `text`, pressed and released in turn: a carriage return as Enter, which apps
/// act on by its key, and any other character as a packet per UTF-16 unit.
fn text_events(text: &str, layout: Layout) -> Vec<Event> {
    let mut events = Vec::new();
    for character in text.chars() {
        let strokes = match character {
            '\r' => vec![virtual_stroke(ENTER, layout)],
            _ => unicode_strokes(character),
        };
        for stroke in strokes {
            events.push((stroke, letme_sys::Direction::Press));
            events.push((stroke, letme_sys::Direction::Release));
        }
    }
    events
}

fn unicode_strokes(character: char) -> Vec<Stroke> {
    let mut units = [0; 2];
    let units = character.encode_utf16(&mut units);
    units.iter().map(|&unit| Stroke::Unicode(unit)).collect()
}

/// The virtual key of a Latin letter (`'A'` to `'Z'`) or a digit (`'0'` to `'9'`), and whether
/// the character is a capital, which needs Shift.
fn shortcut_key(character: char) -> Option<(u16, bool)> {
    if !character.is_ascii_alphanumeric() {
        return None;
    }
    let code = u8::try_from(character.to_ascii_uppercase()).ok()?;
    Some((u16::from(code), character.is_ascii_uppercase()))
}

fn virtual_stroke(code: u16, layout: Layout) -> Stroke {
    let (scan, prefixed) = layout.scan_code(code);
    Stroke::Virtual {
        code,
        scan,
        extended: prefixed || EXTENDED_KEYS.contains(&code),
    }
}

fn layout_modifiers(found: LayoutKey) -> Vec<Modifier> {
    let needed = [
        (found.shift, Modifier::Shift),
        (found.control, Modifier::Control),
        (found.alt, Modifier::Alt),
    ];
    needed
        .into_iter()
        .filter_map(|(needs, modifier)| needs.then_some(modifier))
        .collect()
}

/// The left-hand key of each modifier: `VK_LSHIFT`, `VK_LCONTROL`, `VK_LMENU` and `VK_LWIN`.
fn modifier_code(modifier: Modifier) -> u16 {
    match modifier {
        Modifier::Shift => 0xA0,
        Modifier::Control => 0xA2,
        Modifier::Alt => 0xA4,
        Modifier::Super => 0x5B,
    }
}

const ENTER: u16 = 0x0D;

fn named_code(named: Named) -> Option<u16> {
    let code = match named {
        Named::Enter => ENTER,
        Named::Tab => 0x09,
        Named::Escape => 0x1B,
        Named::Backspace => 0x08,
        Named::Delete => 0x2E,
        Named::Insert => 0x2D,
        Named::Home => 0x24,
        Named::End => 0x23,
        Named::PageUp => 0x21,
        Named::PageDown => 0x22,
        Named::Left => 0x25,
        Named::Up => 0x26,
        Named::Right => 0x27,
        Named::Down => 0x28,
        Named::Function(function) => return function_code(function),
    };
    Some(code)
}

/// F1 to F24 are `VK_F1` (0x70) to `VK_F24` (0x87), in order.
fn function_code(function: FunctionKey) -> Option<u16> {
    u16::from(function.number()).checked_add(0x6F)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::paste_combo;

    const VK_LSHIFT: u16 = 0xA0;
    const VK_LCONTROL: u16 = 0xA2;
    const VK_V: u16 = 0x56;
    const VK_1: u16 = 0x31;
    const VK_A: u16 = 0x41;

    fn code(stroke: Stroke) -> Option<u16> {
        if let Stroke::Virtual { code, .. } = stroke {
            Some(code)
        } else {
            None
        }
    }

    /// The virtual keys or Unicode units sent, with `true` for a press.
    fn sent(log: &[Event]) -> Vec<(Option<u16>, bool)> {
        log.iter()
            .map(|&(stroke, direction)| (code(stroke), direction == letme_sys::Direction::Press))
            .collect()
    }

    fn recorder(log: &mut Vec<Event>) -> impl FnMut(&[Event]) -> Result<()> + '_ {
        |events| {
            log.extend_from_slice(events);
            Ok(())
        }
    }

    #[test]
    fn a_latin_letter_or_digit_in_a_shortcut_is_its_virtual_key() {
        assert_eq!(shortcut_key('v'), Some((VK_V, false)));
        assert_eq!(shortcut_key('V'), Some((VK_V, true)));
        assert_eq!(shortcut_key('1'), Some((VK_1, false)));
        assert_eq!(shortcut_key('é'), None);
        assert_eq!(shortcut_key('+'), None);
    }

    #[test]
    fn the_paste_combo_is_control_and_the_v_key() {
        let combo = paste_combo();
        assert_eq!(combo.modifiers(), [Modifier::Control]);
        assert_eq!(modifier_code(Modifier::Control), VK_LCONTROL);
        let Key::Char(character) = combo.key() else {
            panic!("the paste combo ends in {:?}", combo.key());
        };
        assert_eq!(shortcut_key(character), Some((VK_V, false)));
    }

    #[test]
    fn function_keys_run_from_vk_f1_to_vk_f24() {
        let function = |number| named_code(Named::Function(FunctionKey::new(number).unwrap()));
        assert_eq!(function(1), Some(0x70));
        assert_eq!(function(24), Some(0x87));
    }

    #[test]
    fn the_arrows_and_the_keys_above_them_are_extended_and_enter_is_not() {
        let layout = Layout::foreground();
        for named in [Named::Left, Named::PageUp, Named::Delete, Named::Home] {
            let stroke = virtual_stroke(named_code(named).unwrap(), layout);
            assert!(
                matches!(stroke, Stroke::Virtual { extended: true, .. }),
                "{named:?}"
            );
        }
        let enter = virtual_stroke(named_code(Named::Enter).unwrap(), layout);
        assert!(matches!(
            enter,
            Stroke::Virtual {
                extended: false,
                ..
            }
        ));
    }

    #[test]
    fn text_goes_as_one_packet_per_utf16_unit_and_a_surrogate_pair_as_two() {
        let events = text_events("é🎉", Layout::foreground());
        let units: Vec<(Stroke, bool)> = events
            .into_iter()
            .map(|(stroke, direction)| (stroke, direction == letme_sys::Direction::Press))
            .collect();
        let expected = [
            (Stroke::Unicode(0xE9), true),
            (Stroke::Unicode(0xE9), false),
            (Stroke::Unicode(0xD83C), true),
            (Stroke::Unicode(0xD83C), false),
            (Stroke::Unicode(0xDF89), true),
            (Stroke::Unicode(0xDF89), false),
        ];
        assert_eq!(units, expected);
    }

    #[test]
    fn a_carriage_return_is_enter() {
        let events = text_events("a\rb", Layout::foreground());
        let presses: Vec<Option<u16>> = sent(&events)
            .into_iter()
            .filter_map(|(code, press)| press.then_some(code))
            .collect();
        assert_eq!(presses, [None, Some(ENTER), None]);
    }

    #[test]
    fn a_character_off_the_layout_is_a_packet_alone_and_no_key_in_a_shortcut() {
        let layout = Layout::foreground();
        let mut keyboard = WindowsKeyboard::default();
        let plan = keyboard.character_plan('🎉', layout).unwrap();
        assert_eq!(
            plan.strokes,
            [Stroke::Unicode(0xD83C), Stroke::Unicode(0xDF89)]
        );
        let mut log = Vec::new();
        let control = Key::Modifier(Modifier::Control);
        keyboard.press(control, layout, recorder(&mut log)).unwrap();
        let result = keyboard.press(Key::Char('🎉'), layout, recorder(&mut log));
        assert!(
            matches!(result, Err(Error::NoKeycode(Key::Char('🎉')))),
            "{result:?}"
        );
    }

    /// Every Latin layout types `A` with Shift on the key Windows names `VK_A`.
    #[test]
    fn a_capital_is_released_with_the_shift_its_press_added() {
        let layout = Layout::foreground();
        let mut keyboard = WindowsKeyboard::default();
        let mut log = Vec::new();
        keyboard
            .press(Key::Char('A'), layout, recorder(&mut log))
            .unwrap();
        keyboard
            .release(Key::Char('A'), layout, recorder(&mut log))
            .unwrap();
        let expected = [
            (Some(VK_LSHIFT), true),
            (Some(VK_A), true),
            (Some(VK_A), false),
            (Some(VK_LSHIFT), false),
        ];
        assert_eq!(sent(&log), expected);
    }

    #[test]
    fn a_key_held_in_a_shortcut_is_released_as_it_was_pressed() {
        let layout = Layout::foreground();
        let mut keyboard = WindowsKeyboard::default();
        let mut log = Vec::new();
        let control = Key::Modifier(Modifier::Control);
        keyboard.press(control, layout, recorder(&mut log)).unwrap();
        keyboard
            .press(Key::Char('V'), layout, recorder(&mut log))
            .unwrap();
        keyboard
            .release(control, layout, recorder(&mut log))
            .unwrap();
        keyboard
            .release(Key::Char('V'), layout, recorder(&mut log))
            .unwrap();
        let expected = [
            (Some(VK_LCONTROL), true),
            (Some(VK_LSHIFT), true),
            (Some(VK_V), true),
            (Some(VK_LCONTROL), false),
            (Some(VK_V), false),
            (Some(VK_LSHIFT), false),
        ];
        assert_eq!(sent(&log), expected);
    }

    #[test]
    fn a_press_that_fails_releases_what_it_sent_and_holds_nothing() {
        let layout = Layout::foreground();
        let mut keyboard = WindowsKeyboard::default();
        let mut log = Vec::new();
        let mut calls = 0;
        let refusing = |events: &[Event]| {
            calls += 1;
            log.extend_from_slice(events);
            if calls == 1 {
                Err(Error::Protocol(crate::ProtocolError::new("refused")))
            } else {
                Ok(())
            }
        };
        assert!(keyboard.press(Key::Char('A'), layout, refusing).is_err());
        assert!(keyboard.held.is_empty());
        let releases: Vec<(Option<u16>, bool)> = sent(&log).split_off(2);
        assert_eq!(releases, [(Some(VK_A), false), (Some(VK_LSHIFT), false)]);
    }
}
