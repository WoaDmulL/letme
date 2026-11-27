//! On Wayland the client that set the clipboard sends the data to each app that asks, through a
//! pipe. `letme` sets it from a thread with its own connection, which answers until another client
//! takes over. Data control lets a client without a window do both.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use super::connection::{Event, unreadable};
use super::{Connection, Shared, lock};
use crate::backend::{Clipboard, timing};
use crate::proto::wayland::data_control::{self, DeviceEvent, OfferEvent, SourceEvent};
use crate::proto::wayland::interface;
use crate::{Content, Error, ProtocolError, Result, TEXT_MIME};

/// The names text goes by besides [`TEXT_MIME`]: older apps and X11 apps under `XWayland` ask
/// for these.
const TEXT_NAMES: [&str; 2] = ["text/plain", "UTF8_STRING"];

pub(crate) struct WaylandClipboard {
    connection: Shared,
    owner: OwnerSettings,
    manager: u32,
    seat: u32,
    /// When the paste keys can have gone out after the last [`Clipboard::write`], and the time
    /// of each read since.
    written: Option<(Instant, Receiver<Instant>)>,
}

/// What the owner thread needs to connect on its own.
#[derive(Debug, Clone)]
pub(crate) struct OwnerSettings {
    pub(crate) socket: PathBuf,
    pub(crate) interface: (&'static str, u32),
}

impl WaylandClipboard {
    pub(crate) fn new(connection: Shared, owner: OwnerSettings, manager: u32, seat: u32) -> Self {
        Self {
            connection,
            owner,
            manager,
            seat,
            written: None,
        }
    }
}

impl Clipboard for WaylandClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        let (owned, owned_receiver) = mpsc::channel();
        let (fetched, fetched_receiver) = mpsc::channel();
        let settings = self.owner.clone();
        thread::Builder::new()
            .name("letme-clipboard".to_owned())
            .spawn(move || serve(&settings, &content, &owned, &fetched))
            .map_err(Error::Thread)?;
        owned_receiver
            .recv()
            .unwrap_or_else(|_thread_ended| Err(not_owned()))?;
        let keys_sent = timing::deadline(timing::CLIPBOARD_SETTLE);
        self.written = Some((keys_sent, fetched_receiver));
        Ok(())
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        let mut connection = lock(&self.connection);
        let device = connection.new_id();
        connection.send(data_control::get_data_device(
            self.manager,
            device,
            self.seat,
        ))?;
        let events = connection.roundtrip()?;
        let (selection, offers) = selection(device, &events)?;
        let wanted = selection
            .and_then(|offer| offers.get(&offer).map(|types| (offer, types)))
            .and_then(|(offer, types)| Some((offer, pick(mime, types)?)));
        let data = match wanted {
            Some((offer, name)) => receive(&mut connection, offer, name).map(Some),
            None => Ok(None),
        };
        let released = release(&mut connection, device, offers.keys());
        let data = data?;
        released?;
        Ok(data)
    }

    /// Waits for a read that starts once the paste keys can have gone out, then until reads stop
    /// for [`timing::PASTE_LINGER`].
    fn wait_for_reader(&mut self, timeout: Duration) {
        if let Some((keys_sent, fetched)) = &self.written {
            wait_for_paste(*keys_sent, fetched, timeout);
        }
    }
}

/// `false` when no read starts after `keys_sent` before `timeout` passes.
fn wait_for_paste(keys_sent: Instant, fetched: &Receiver<Instant>, timeout: Duration) -> bool {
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

/// The types each offer can give its data as.
type Offers = HashMap<u32, Vec<String>>;

/// The offer the clipboard holds now, if any, and the types of each offer the events made.
fn selection(device: u32, events: &[Event]) -> Result<(Option<u32>, Offers)> {
    let mut offers = Offers::new();
    let mut selection = None;
    for event in events {
        if event.object == device {
            match data_control::device_event(&event.bytes).ok_or_else(unreadable)? {
                DeviceEvent::DataOffer(offer) => {
                    offers.insert(offer, Vec::new());
                }
                DeviceEvent::Selection(offer) => selection = Some(offer),
                DeviceEvent::Other => {}
            }
        } else if let Some(types) = offers.get_mut(&event.object) {
            match data_control::offer_event(&event.bytes).ok_or_else(unreadable)? {
                OfferEvent::Offer(name) => types.push(name),
                OfferEvent::Other => {}
            }
        }
    }
    Ok((selection.filter(|&offer| offer != 0), offers))
}

/// The offered type to ask for: `mime` itself, or for text one of its other names.
fn pick<'a>(mime: &str, offered: &'a [String]) -> Option<&'a str> {
    let names = if mime == TEXT_MIME {
        &TEXT_NAMES[..]
    } else {
        &[]
    };
    std::iter::once(mime)
        .chain(names.iter().copied())
        .find_map(|name| offered.iter().find(|offered| *offered == name))
        .map(String::as_str)
}

/// The owner writes the data into a pipe and closes it. A hung owner never closes it, so each
/// wait for more has a limit.
fn receive(connection: &mut Connection, offer: u32, mime: &str) -> Result<Vec<u8>> {
    let (mut reader, writer) = letme_sys::pipe().map_err(no_pipe)?;
    connection.send_with_fd(data_control::receive(offer, mime), writer.as_fd())?;
    drop(writer);
    let mut data = Vec::new();
    let mut chunk = [0; 16384];
    loop {
        let readable =
            letme_sys::wait_readable(reader.as_fd(), timing::SELECTION_REPLY).map_err(no_pipe)?;
        if !readable {
            return Err(no_answer());
        }
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(data),
            Ok(count) => data.extend_from_slice(chunk.get(..count).unwrap_or(&[])),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(no_pipe(error)),
        }
    }
}

fn release<'a>(
    connection: &mut Connection,
    device: u32,
    offers: impl IntoIterator<Item = &'a u32>,
) -> Result<()> {
    for &offer in offers {
        connection.send(data_control::destroy(offer))?;
    }
    connection.send(data_control::destroy(device))
}

/// The owner thread. Sends one message on `ready` once it owns the clipboard or failed to, and
/// the time of each read on `fetched`.
fn serve(
    settings: &OwnerSettings,
    content: &Content,
    ready: &Sender<Result<()>>,
    fetched: &Sender<Instant>,
) {
    let taken = Connection::open(&settings.socket)
        .and_then(|connection| Owner::take(connection, settings.interface, content));
    let (mut owner, early) = match taken {
        Ok(taken) => taken,
        Err(error) => {
            tell(ready, Err(error));
            return;
        }
    };
    tell(ready, Ok(()));
    for event in early {
        if !owner.handle(&event, content, fetched) {
            return;
        }
    }
    while let Ok(Some(event)) = owner.connection.next_event(None) {
        if !owner.handle(&event, content, fetched) {
            return;
        }
    }
}

/// A send fails only when the receiver is gone, and then no one waits for the message.
fn tell<T>(sender: &Sender<T>, message: T) {
    let _no_one_waits = sender.send(message);
}

struct Owner {
    connection: Connection,
    source: u32,
}

impl Owner {
    /// Owns the clipboard, with the events that came while taking it: a clipboard manager can
    /// ask for the data before the owner is ready.
    fn take(
        mut connection: Connection,
        manager_interface: (&'static str, u32),
        content: &Content,
    ) -> Result<(Self, Vec<Event>)> {
        let seat = connection.bind(interface::SEAT)?.ok_or_else(not_owned)?;
        let manager = connection.bind(manager_interface)?.ok_or_else(not_owned)?;
        let source = connection.new_id();
        connection.send(data_control::create_data_source(manager, source))?;
        for mime in offered(content) {
            connection.send(data_control::offer(source, mime))?;
        }
        let device = connection.new_id();
        connection.send(data_control::get_data_device(manager, device, seat))?;
        connection.send(data_control::set_selection(device, source))?;
        let events = connection.roundtrip()?;
        let cancelled = events.iter().any(|event| {
            event.object == source
                && data_control::source_event(&event.bytes) == Some(SourceEvent::Cancelled)
        });
        if cancelled {
            return Err(not_owned());
        }
        Ok((Self { connection, source }, events))
    }

    /// Answers one event. `false` once another client took the clipboard, or the compositor
    /// sent what the owner cannot read.
    fn handle(&mut self, event: &Event, content: &Content, fetched: &Sender<Instant>) -> bool {
        if event.object != self.source {
            return true;
        }
        match data_control::source_event(&event.bytes) {
            Some(SourceEvent::Send(_)) => {
                let read = Instant::now();
                let sent = self
                    .connection
                    .take_fd()
                    .is_some_and(|fd| send_data(fd, content.data()));
                if sent {
                    tell(fetched, read);
                }
                true
            }
            Some(SourceEvent::Other) => true,
            Some(SourceEvent::Cancelled) | None => false,
        }
    }
}

/// The source sends the same bytes for each.
fn offered(content: &Content) -> Vec<&str> {
    let mut types = vec![content.mime()];
    if content.mime() == TEXT_MIME {
        types.extend(TEXT_NAMES);
    }
    types
}

/// Writes in pieces a pipe takes at once, so a reader that stops reading cannot hold the owner.
/// `false` when the reader did not take the data.
fn send_data(fd: OwnedFd, data: &[u8]) -> bool {
    let mut pipe = File::from(fd);
    for piece in data.chunks(letme_sys::PIPE_BUF) {
        let writable = letme_sys::wait_writable(pipe.as_fd(), timing::SELECTION_REPLY);
        if !matches!(writable, Ok(true)) || pipe.write_all(piece).is_err() {
            return false;
        }
    }
    true
}

fn not_owned() -> Error {
    Error::Protocol(ProtocolError::new(
        "the compositor did not let letme set the clipboard",
    ))
}

fn no_answer() -> Error {
    Error::Protocol(ProtocolError::new(
        "the app that owns the clipboard did not answer",
    ))
}

fn no_pipe(error: io::Error) -> Error {
    Error::Protocol(ProtocolError::caused_by(
        "the clipboard data could not pass through a pipe",
        error,
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, Log, Request, event, message, uints};
    use super::*;

    const REGISTRY: u32 = 2;
    const MANAGER: u32 = 40;
    const SEAT: u32 = 41;
    const OFFER: u32 = 0xff00_0001;

    /// A compositor whose clipboard holds `text/plain` from an owner that writes `answer`, or
    /// never answers when it is `None`.
    fn compositor(answer: Option<&'static [u8]>) -> impl FnMut(&Request, &Log) -> Vec<Vec<u8>> {
        move |request, log| {
            if request.object == MANAGER && request.opcode == 1 {
                return selection_of_text(request.word(0));
            }
            let receive = request.object == OFFER && request.opcode == 0;
            if let Some(answer) = answer.filter(|_| receive) {
                let mut pipe = log.take_last_file().unwrap();
                pipe.write_all(answer).unwrap();
            }
            Vec::new()
        }
    }

    /// The events that tell `device` the clipboard holds `text/plain`.
    fn selection_of_text(device: u32) -> Vec<Vec<u8>> {
        let text = message(OFFER, 0, |args| {
            args.string("text/plain");
        });
        vec![uints(device, 0, &[OFFER]), text, uints(device, 1, &[OFFER])]
    }

    fn clipboard(answer: Option<&'static [u8]>) -> WaylandClipboard {
        let (connection, _log) = fake_server::serve_with(compositor(answer));
        let owner = OwnerSettings {
            socket: PathBuf::new(),
            interface: interface::EXT_DATA_CONTROL_MANAGER,
        };
        WaylandClipboard::new(Arc::new(Mutex::new(connection)), owner, MANAGER, SEAT)
    }

    /// A compositor where another client takes the clipboard as soon as a source sets it.
    fn rival() -> impl FnMut(&Request, &Log) -> Vec<Vec<u8>> {
        let offered = [
            (1, interface::SEAT),
            (2, interface::EXT_DATA_CONTROL_MANAGER),
        ];
        let (mut manager, mut source, mut device) = (None, None, None);
        move |request, _| {
            let mut events = fake_server::globals(request, &offered);
            if let Some((2, id)) = fake_server::bound(request, REGISTRY) {
                manager = Some(id);
            } else if Some(request.object) == manager {
                match request.opcode {
                    0 => source = Some(request.word(0)),
                    _ => device = Some(request.word(0)),
                }
            } else if Some(request.object) == device {
                events.extend(source.map(|source| uints(source, 1, &[])));
            }
            events
        }
    }

    #[test]
    fn a_read_takes_the_offered_type_through_a_pipe() {
        let mut clipboard = clipboard(Some(b"copied"));
        let data = clipboard.read(TEXT_MIME).unwrap();
        assert_eq!(data.as_deref(), Some(&b"copied"[..]));
        assert_eq!(clipboard.read("image/png").unwrap(), None);
    }

    #[test]
    fn an_owner_that_never_answers_is_reported() {
        let mut clipboard = clipboard(None);
        let result = clipboard.read(TEXT_MIME);
        assert!(matches!(result, Err(Error::Protocol(_))), "{result:?}");
    }

    #[test]
    fn a_source_another_client_replaces_at_once_does_not_own_the_clipboard() {
        let (mut connection, _log) = fake_server::serve_with(rival());
        connection.read_registry().unwrap();
        let content = Content::text("copied");
        let taken = Owner::take(connection, interface::EXT_DATA_CONTROL_MANAGER, &content);
        assert!(matches!(taken, Err(Error::Protocol(_))));
    }

    #[test]
    fn a_read_before_the_paste_keys_does_not_end_the_wait() {
        let (fetched, reads) = mpsc::channel();
        let keys_sent = timing::deadline(timing::CLIPBOARD_SETTLE);
        fetched.send(Instant::now()).unwrap();
        assert!(!wait_for_paste(keys_sent, &reads, timing::PASTE_LINGER));
        fetched.send(keys_sent).unwrap();
        assert!(wait_for_paste(keys_sent, &reads, timing::PASTE_LINGER));
    }

    #[test]
    fn a_reader_that_stops_reading_does_not_hold_the_owner() {
        let (_reader, writer) = letme_sys::pipe().unwrap();
        assert!(!send_data(OwnedFd::from(writer), &vec![0; 1 << 20]));
    }

    #[test]
    fn the_selection_names_its_offer_and_the_offer_its_types() {
        const DEVICE: u32 = 5;
        let events = [
            event(DEVICE, 0, |args| {
                args.object(OFFER);
            }),
            event(OFFER, 0, |args| {
                args.string("text/plain");
            }),
            event(OFFER, 0, |args| {
                args.string("image/png");
            }),
            event(DEVICE, 1, |args| {
                args.object(OFFER);
            }),
        ];
        let (selection, offers) = selection(DEVICE, &events).unwrap();
        assert_eq!(selection, Some(OFFER));
        assert_eq!(offers[&OFFER], ["text/plain", "image/png"]);
    }

    #[test]
    fn an_empty_clipboard_has_no_selection() {
        let events = [event(5, 1, |args| {
            args.object(0);
        })];
        assert_eq!(selection(5, &events).unwrap().0, None);
    }

    #[test]
    fn text_is_asked_for_by_another_name_when_its_own_is_missing() {
        let offered = ["UTF8_STRING".to_owned(), "image/png".to_owned()];
        assert_eq!(pick(TEXT_MIME, &offered), Some("UTF8_STRING"));
        assert_eq!(pick("image/png", &offered), Some("image/png"));
        assert_eq!(pick("image/jpeg", &offered), None);
    }

    #[test]
    fn text_is_offered_by_every_name() {
        assert_eq!(
            offered(&Content::text("hi")),
            [TEXT_MIME, "text/plain", "UTF8_STRING"]
        );
        assert_eq!(offered(&Content::png(vec![])), ["image/png"]);
    }
}
