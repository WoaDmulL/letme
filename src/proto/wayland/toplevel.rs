//! `wlr_foreign_toplevel_management_unstable_v1`: other clients' windows, and a request to
//! activate one.

use crate::proto::wire::{read_message, request, words};

const ACTIVATED: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ManagerEvent {
    /// A new window handle.
    Toplevel(u32),
    /// The compositor destroyed the manager.
    Finished,
    Other,
}

pub(crate) fn manager_event(message: &[u8]) -> Option<ManagerEvent> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => ManagerEvent::Toplevel(args.uint()?),
        1 => ManagerEvent::Finished,
        _ => ManagerEvent::Other,
    })
}

/// The compositor can still announce windows until it sends `Finished`.
pub(crate) fn stop(manager: u32) -> Option<Vec<u8>> {
    request(manager, 0, |_| {})
}

/// Asks the compositor to focus the window for `seat`.
pub(crate) fn activate(handle: u32, seat: u32) -> Option<Vec<u8>> {
    request(handle, 4, |args| {
        args.object(seat);
    })
}

pub(crate) fn destroy(handle: u32) -> Option<Vec<u8>> {
    request(handle, 7, |_| {})
}

/// An event of a window handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Event {
    Title(String),
    AppId(String),
    /// Whether the window has the focus now.
    Activated(bool),
    Closed,
    Other,
}

pub(crate) fn event(message: &[u8]) -> Option<Event> {
    let (opcode, mut args) = read_message(message)?;
    Some(match opcode {
        0 => Event::Title(args.string()?),
        1 => Event::AppId(args.string()?),
        4 => Event::Activated(words(args.array()?).any(|state| state == ACTIVATED)),
        6 => Event::Closed,
        _ => Event::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(states: &[u32]) -> Vec<u8> {
        let array: Vec<u8> = states
            .iter()
            .flat_map(|state| state.to_ne_bytes())
            .collect();
        request(12, 4, |args| {
            args.array(&array);
        })
        .unwrap()
    }

    #[test]
    fn the_state_array_says_whether_the_window_is_active() {
        assert_eq!(event(&state(&[0, ACTIVATED])), Some(Event::Activated(true)));
        assert_eq!(event(&state(&[])), Some(Event::Activated(false)));
    }

    #[test]
    fn a_truncated_title_is_unreadable() {
        let bytes = request(12, 0, |args| {
            args.uint(8);
        })
        .unwrap();
        assert_eq!(event(&bytes), None);
    }

    #[test]
    fn the_manager_announces_windows_until_it_finishes() {
        let toplevel = request(6, 0, |args| {
            args.object(0xff00_0001);
        })
        .unwrap();
        assert_eq!(
            manager_event(&toplevel),
            Some(ManagerEvent::Toplevel(0xff00_0001))
        );
        let finished = request(6, 1, |_| {}).unwrap();
        assert_eq!(manager_event(&finished), Some(ManagerEvent::Finished));
    }
}
