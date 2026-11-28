//! On Wayland the client that set the clipboard sends the data to each app that asks, through a
//! pipe. `letme` sets it from a thread with its own connection, which answers until another client
//! takes over. Data control lets a client without a window do both.

use std::collections::HashMap;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use super::connection::{Event, unreadable};
use super::{Connection, Shared, lock};
use crate::backend::paste_wait::wait_for_paste;
use crate::backend::pipe::{self, no_pipe};
use crate::backend::sync::{Ended, ending, tell};
use crate::backend::{Clipboard, Keeper, timing};
use crate::proto::mime::{content_for, offered, pick};
use crate::proto::wayland::data_control::{self, DeviceEvent, OfferEvent, SourceEvent};
use crate::proto::wayland::interface;
use crate::{Content, Error, ProtocolError, Result};

pub(crate) struct WaylandClipboard {
    connection: Shared,
    owner: OwnerSettings,
    manager: u32,
    seat: u32,
    /// When the paste keys can have gone out after the last [`Clipboard::write`], and the time
    /// of each read since.
    written: Option<(Instant, Receiver<Instant>)>,
    /// The end of the last owner thread.
    owner_ended: Option<Ended>,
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
            owner_ended: None,
        }
    }
}

impl WaylandClipboard {
    fn own(&mut self, contents: Vec<Content>) -> Result<()> {
        let (owned, owned_receiver) = mpsc::channel();
        let (fetched, fetched_receiver) = mpsc::channel();
        let (owner_ending, owner_ended) = ending();
        let settings = self.owner.clone();
        thread::Builder::new()
            .name("letme-clipboard".to_owned())
            .spawn(move || {
                serve(&settings, &contents, &owned, &fetched);
                drop(owner_ending);
            })
            .map_err(Error::Thread)?;
        owned_receiver
            .recv()
            .unwrap_or_else(|_thread_ended| Err(not_owned()))?;
        let keys_sent = timing::deadline(timing::CLIPBOARD_SETTLE);
        self.written = Some((keys_sent, fetched_receiver));
        self.owner_ended = Some(owner_ended);
        Ok(())
    }

    /// Leaves the clipboard without a source. The compositor cancels the owner thread's source,
    /// and the thread ends.
    fn clear(&mut self) -> Result<()> {
        let mut connection = lock(&self.connection);
        let device = connection.new_id();
        connection.send(data_control::get_data_device(
            self.manager,
            device,
            self.seat,
        ))?;
        connection.send(data_control::set_selection(device, 0))?;
        let events = connection.roundtrip()?;
        let (_, offers) = selection(device, &events)?;
        release(&mut connection, device, offers.keys())
    }

    /// Runs `action` on the offer the clipboard holds now and its types, then releases every
    /// offer the compositor made.
    fn with_selection<T>(
        &mut self,
        action: impl FnOnce(&mut Connection, Option<(u32, &[String])>) -> Result<T>,
    ) -> Result<T> {
        let mut connection = lock(&self.connection);
        let device = connection.new_id();
        connection.send(data_control::get_data_device(
            self.manager,
            device,
            self.seat,
        ))?;
        let events = connection.roundtrip()?;
        let (selection, offers) = selection(device, &events)?;
        let held =
            selection.and_then(|offer| offers.get(&offer).map(|types| (offer, types.as_slice())));
        let result = action(&mut connection, held);
        let released = release(&mut connection, device, offers.keys());
        let result = result?;
        released?;
        Ok(result)
    }
}

impl Clipboard for WaylandClipboard {
    fn write(&mut self, content: Content) -> Result<()> {
        self.own(vec![content])
    }

    fn read(&mut self, mime: &str) -> Result<Option<Vec<u8>>> {
        self.with_selection(|connection, held| {
            let wanted = held.and_then(|(offer, types)| Some((offer, pick(mime, types)?)));
            match wanted {
                Some((offer, name)) => receive(connection, offer, name).map(Some),
                None => Ok(None),
            }
        })
    }

    fn save(&mut self) -> Result<Vec<Content>> {
        self.with_selection(|connection, held| {
            let Some((offer, types)) = held else {
                return Ok(Vec::new());
            };
            save_types(connection, offer, types)
        })
    }

    fn restore(&mut self, saved: Vec<Content>) -> Result<()> {
        if saved.is_empty() {
            return self.clear();
        }
        self.own(saved)
    }

    /// Waits for a read that starts once the paste keys can have gone out, then until reads stop
    /// for [`timing::PASTE_LINGER`].
    fn wait_for_reader(&mut self, timeout: Duration) {
        if let Some((keys_sent, fetched)) = &self.written {
            wait_for_paste(*keys_sent, fetched, timeout);
        }
    }

    fn keeper(&mut self) -> Option<Keeper> {
        let owner_ended = self.owner_ended.clone()?;
        Some(Box::new(move |timeout| owner_ended.wait(timeout)))
    }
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

/// The data of each of `types` the owner gives. A type it fails to give is left out, so that one
/// type does not stop `insert`.
fn save_types(connection: &mut Connection, offer: u32, types: &[String]) -> Result<Vec<Content>> {
    let mut saved = Vec::new();
    for name in types {
        match receive(connection, offer, name) {
            Ok(data) => saved.push(Content::new(name.clone(), data)),
            Err(Error::Disconnected(error)) => return Err(Error::Disconnected(error)),
            Err(_) => {}
        }
    }
    Ok(saved)
}

fn receive(connection: &mut Connection, offer: u32, mime: &str) -> Result<Vec<u8>> {
    let (reader, writer) = letme_sys::pipe().map_err(no_pipe)?;
    connection.send_with_fd(data_control::receive(offer, mime), writer.as_fd())?;
    drop(writer);
    pipe::read_data(reader.into())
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
    contents: &[Content],
    ready: &Sender<Result<()>>,
    fetched: &Sender<Instant>,
) {
    letme_sys::block_sigpipe();
    let taken = Connection::open(&settings.socket)
        .and_then(|connection| Owner::take(connection, settings.interface, contents));
    let (mut owner, early) = match taken {
        Ok(taken) => taken,
        Err(error) => {
            tell(ready, Err(error));
            return;
        }
    };
    tell(ready, Ok(()));
    for event in early {
        if !owner.handle(&event, contents, fetched) {
            return;
        }
    }
    while let Ok(Some(event)) = owner.connection.next_event(None) {
        if !owner.handle(&event, contents, fetched) {
            return;
        }
    }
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
        contents: &[Content],
    ) -> Result<(Self, Vec<Event>)> {
        let seat = connection.bind(interface::SEAT)?.ok_or_else(not_owned)?;
        let manager = connection.bind(manager_interface)?.ok_or_else(not_owned)?;
        let source = connection.new_id();
        connection.send(data_control::create_data_source(manager, source))?;
        for (mime, _) in offered(contents) {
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
    fn handle(&mut self, event: &Event, contents: &[Content], fetched: &Sender<Instant>) -> bool {
        if event.object != self.source {
            return true;
        }
        match data_control::source_event(&event.bytes) {
            Some(SourceEvent::Send(mime)) => {
                let read = Instant::now();
                let data = content_for(contents, &mime).map_or(&[][..], Content::data);
                let sent = self
                    .connection
                    .take_fd()
                    .is_some_and(|fd| pipe::send_data(fd, data));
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

fn not_owned() -> Error {
    Error::Protocol(ProtocolError::new(
        "the compositor did not let letme set the clipboard",
    ))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::{Arc, Mutex};

    use super::super::fake_server::{self, DataControlServer, Log, Request, event, message, uints};
    use super::*;
    use crate::TEXT_MIME;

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
    fn an_owner_that_never_answers_is_no_answer_and_leaves_the_connection_open() {
        let mut clipboard = clipboard(None);
        let result = clipboard.read(TEXT_MIME);
        assert!(matches!(result, Err(Error::NoAnswer)), "{result:?}");
        assert_eq!(clipboard.read("image/png").unwrap(), None);
    }

    #[test]
    fn a_source_another_client_replaces_at_once_does_not_own_the_clipboard() {
        let (mut connection, _log) = fake_server::serve_with(rival());
        connection.read_registry().unwrap();
        let contents = [Content::text("copied")];
        let taken = Owner::take(connection, interface::EXT_DATA_CONTROL_MANAGER, &contents);
        assert!(matches!(taken, Err(Error::Protocol(_))));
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

    /// A clipboard whose connections, the owner thread's too, reach `compositor`.
    fn on_compositor(compositor: &DataControlServer) -> WaylandClipboard {
        let mut connection = Connection::open(&compositor.socket).unwrap();
        let seat = connection.bind(interface::SEAT).unwrap().unwrap();
        let manager_interface = interface::EXT_DATA_CONTROL_MANAGER;
        let manager = connection.bind(manager_interface).unwrap().unwrap();
        let owner = OwnerSettings {
            socket: compositor.socket.clone(),
            interface: manager_interface,
        };
        WaylandClipboard::new(Arc::new(Mutex::new(connection)), owner, manager, seat)
    }

    #[test]
    fn an_empty_restore_unsets_the_selection_and_ends_the_owner_thread() {
        let compositor = DataControlServer::start("clear");
        let mut clipboard = on_compositor(&compositor);
        clipboard.write(Content::text("secret")).unwrap();
        assert!(compositor.has_selection());
        let keeper = clipboard.keeper().unwrap();
        clipboard.restore(Vec::new()).unwrap();
        assert!(!compositor.has_selection());
        assert!(keeper(Some(timing::SELECTION_REPLY)));
    }

    #[test]
    fn a_keeper_with_a_limit_gives_up_while_letme_owns_the_clipboard_and_can_wait_again() {
        let compositor = DataControlServer::start("keep");
        let mut clipboard = on_compositor(&compositor);
        clipboard.write(Content::text("kept")).unwrap();
        assert!(!clipboard.keeper().unwrap()(Some(
            timing::SILENT_SERVER_REPLY
        )));
        assert!(!clipboard.keeper().unwrap()(Some(
            timing::SILENT_SERVER_REPLY
        )));
        on_compositor(&compositor)
            .write(Content::text("taken"))
            .unwrap();
        assert!(clipboard.keeper().unwrap()(Some(timing::SELECTION_REPLY)));
    }

    #[test]
    fn a_save_takes_every_offered_type() {
        let mut clipboard = clipboard(Some(b"copied"));
        let saved = clipboard.save().unwrap();
        assert_eq!(saved, [Content::new("text/plain", b"copied".to_vec())]);
    }
}
