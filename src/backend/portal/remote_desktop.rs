//! A `RemoteDesktop` session: `CreateSession`, `SelectDevices`, `Start`, then `ConnectToEIS`.
//! The first three answer through a `Request` object's `Response` signal: the portal names the
//! object after the caller and a token the caller picks, so `letme` subscribes before it calls.
//! `Start` opens the dialog unless a restore token lets the portal skip it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use super::bus::{Bus, unreadable};
use super::clipboard;
use super::{PORTAL, PORTAL_PATH, REMOTE_DESKTOP, Settings, Started, Wants, token};
use crate::backend::timing;
use crate::proto::dbus::{Message, NO_REPLY_EXPECTED, Rule, Value};
use crate::{Error, Permission, Persist, ProtocolError, Result};

const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
/// A call the bus starts the portal for, when it does not run yet: the signals `letme` waits for
/// come only from the unique name that owns the portal's name.
const PEER: &str = "org.freedesktop.DBus.Peer";
const KEYBOARD: u32 = 1;
const POINTER: u32 = 2;
/// The `Response` code for a request the user cancelled.
const CANCELLED: u32 = 1;

/// The handle tokens of this process, so two requests on one connection never share a path.
static NEXT_TOKEN: AtomicU32 = AtomicU32::new(0);

pub(super) fn start(bus: Bus, settings: &Settings, wants: Wants) -> Result<Started> {
    let bus = Arc::new(bus);
    let ping = Message::method_call(PORTAL, PORTAL_PATH, PEER, "Ping", Vec::new());
    bus.call(&ping, timing::BUS_REPLY)?;
    let session_token = next_token();
    let handle = object_path("session", &bus, &session_token);
    let created = request(
        &bus,
        "CreateSession",
        Vec::new(),
        vec![("session_handle_token", Value::String(session_token))],
        timing::PORTAL_DIALOG,
    )?;
    let returned = created.get("session_handle").and_then(Value::as_str);
    if returned != Some(handle.as_str()) {
        return Err(unreadable());
    }
    let link = Arc::new(Link::new(Arc::clone(&bus), handle));
    let events = if wants.clipboard {
        Some(clipboard::request(&link)?)
    } else {
        None
    };
    select_devices(&link, settings)?;
    let results = request(
        &bus,
        "Start",
        vec![link.session(), Value::string("")],
        Vec::new(),
        settings.dialog,
    )?;
    if let Some(file) = settings.kept_token_file() {
        let restore = results.get("restore_token").and_then(Value::as_str);
        let _token_not_kept = token::save(file, restore);
    }
    let devices = results.get("devices").and_then(Value::as_u32).unwrap_or(0);
    if wants.input && devices & (KEYBOARD | POINTER) == 0 {
        return Err(Error::NotPermitted(Permission::RemoteDesktop));
    }
    let eis = if wants.input {
        Some(connect_to_eis(&link)?)
    } else {
        None
    };
    let enabled = results.get("clipboard_enabled").and_then(Value::as_bool) == Some(true);
    let clipboard = match events {
        Some(events) if enabled => Some(clipboard::start(&link, events)?),
        Some(_) | None => None,
    };
    Ok(Started {
        eis,
        clipboard,
        session: Box::new(link),
    })
}

fn select_devices(link: &Link, settings: &Settings) -> Result<()> {
    let mut options = vec![
        ("types", Value::Uint32(KEYBOARD | POINTER)),
        (
            "persist_mode",
            Value::Uint32(persist_mode(settings.persist)),
        ),
    ];
    if let Some(restore) = settings.kept_token_file().and_then(token::read) {
        options.push(("restore_token", Value::String(restore)));
    }
    let arguments = vec![link.session()];
    let selected = request(
        link.bus(),
        "SelectDevices",
        arguments,
        options,
        timing::PORTAL_DIALOG,
    );
    selected.map(drop)
}

fn persist_mode(persist: Persist) -> u32 {
    match persist {
        Persist::Never => 0,
        Persist::WhileRunning => 1,
        Persist::UntilRevoked => 2,
    }
}

fn connect_to_eis(link: &Link) -> Result<std::os::fd::OwnedFd> {
    let call = portal_call(
        "ConnectToEIS",
        vec![link.session(), Value::dict(Vec::new())],
    );
    let mut reply = link.bus().call(&call, timing::BUS_REPLY)?;
    let fd = reply.message.arg(0).cloned().ok_or_else(unreadable)?;
    reply.take_fd(&fd).ok_or_else(unreadable)
}

/// Calls `method` with `arguments` and then the options, and returns the results its
/// `Response` carries within `wait`.
fn request(
    bus: &Bus,
    method: &str,
    mut arguments: Vec<Value>,
    mut options: Vec<(&str, Value)>,
    wait: Duration,
) -> Result<Value> {
    let handle_token = next_token();
    let path = object_path("request", bus, &handle_token);
    let rule = Rule::signal(PORTAL, Some(&path), REQUEST, Some("Response"));
    let (responses, response) = mpsc::channel();
    bus.subscribe(rule.clone(), Some(PORTAL), responses)?;
    options.push(("handle_token", Value::String(handle_token)));
    arguments.push(Value::dict(options));
    let answered = bus
        .call(&portal_call(method, arguments), timing::BUS_REPLY)
        .and_then(|reply| {
            let returned = reply.message.arg(0).and_then(Value::as_str);
            if returned != Some(path.as_str()) {
                return Err(unreadable());
            }
            response.recv_timeout(wait).map_err(|error| match error {
                RecvTimeoutError::Timeout => unanswered(bus, &path),
                RecvTimeoutError::Disconnected => bus_ended(),
            })
        });
    let _no_more_responses = bus.unsubscribe(&rule);
    let signal = answered?;
    match (signal.arg(0).and_then(Value::as_u32), signal.arg(1)) {
        (Some(0), Some(results)) => Ok(results.clone()),
        (Some(CANCELLED), _) => Err(Error::NotPermitted(Permission::RemoteDesktop)),
        (Some(_), _) => {
            let message = format!("the portal ended {method} without a result");
            Err(Error::Protocol(ProtocolError::new(message)))
        }
        (None, _) => Err(unreadable()),
    }
}

/// Closes a request the user did not answer, so its dialog goes away.
fn unanswered(bus: &Bus, path: &str) -> Error {
    let mut close = Message::method_call(PORTAL, path, REQUEST, "Close", Vec::new());
    close.flags |= NO_REPLY_EXPECTED;
    let _dialog_stays = bus.send_only(&close);
    Error::NotPermitted(Permission::RemoteDesktop)
}

/// A subscription's channel closes only when the connection ends.
fn bus_ended() -> Error {
    Error::Disconnected(std::io::Error::new(
        std::io::ErrorKind::ConnectionAborted,
        "the session bus connection ended before the portal answered",
    ))
}

/// A session on its connection. Dropping the last one closes the session.
pub(super) struct Link {
    bus: Arc<Bus>,
    handle: String,
}

impl Link {
    fn new(bus: Arc<Bus>, handle: String) -> Self {
        Self { bus, handle }
    }

    pub(super) fn bus(&self) -> &Bus {
        &self.bus
    }

    pub(super) fn handle(&self) -> &str {
        &self.handle
    }

    pub(super) fn session(&self) -> Value {
        Value::ObjectPath(self.handle.clone())
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let mut close = Message::method_call(PORTAL, &self.handle, SESSION, "Close", Vec::new());
        close.flags |= NO_REPLY_EXPECTED;
        let _session_already_gone = self.bus.send_only(&close);
    }
}

pub(super) fn portal_call(method: &str, arguments: Vec<Value>) -> Message {
    Message::method_call(PORTAL, PORTAL_PATH, REMOTE_DESKTOP, method, arguments)
}

/// `/org/freedesktop/portal/desktop/<kind>/<sender>/<token>`, where the sender is the unique
/// name without its `:` and with each `.` as `_`.
fn object_path(kind: &str, bus: &Bus, token: &str) -> String {
    let sender = bus.unique_name().trim_start_matches(':').replace('.', "_");
    format!("{PORTAL_PATH}/{kind}/{sender}/{token}")
}

fn next_token() -> String {
    format!("letme{}", NEXT_TOKEN.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::super::fake_bus::{self, End, Portal};
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("letme-rd-{}-{name}", std::process::id()));
        let _fresh = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const EVERYTHING: Wants = Wants {
        input: true,
        clipboard: true,
    };

    fn keeping(file: &Path, persist: Persist) -> Settings {
        Settings {
            token_file: Some(file.to_owned()),
            persist,
            ..fake_bus::settings()
        }
    }

    fn select_option(log: &fake_bus::Log, key: &str) -> Option<Value> {
        let select = &log.calls("SelectDevices")[0];
        select.arg(1).and_then(|options| options.get(key)).cloned()
    }

    #[test]
    fn a_started_session_hands_over_eis_and_keeps_the_new_token() {
        let dir = scratch("started");
        let file = dir.join("restore-token");
        fs::write(&file, "old-token").unwrap();
        let (bus, log) = fake_bus::serve(fake_bus::portal(Portal::default()));
        let settings = keeping(&file, Persist::UntilRevoked);
        let started = start(bus, &settings, EVERYTHING).unwrap();
        assert!(started.eis.is_some());
        assert!(started.clipboard.is_some());
        let select = &log.calls("SelectDevices")[0];
        let options = select.arg(1).unwrap();
        assert_eq!(options.get("types").and_then(Value::as_u32), Some(3));
        assert_eq!(options.get("persist_mode").and_then(Value::as_u32), Some(2));
        assert_eq!(
            options.get("restore_token").and_then(Value::as_str),
            Some("old-token")
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "new-token");
        let order: Vec<_> = log
            .messages()
            .into_iter()
            .filter_map(|message| message.member)
            .filter(|member| {
                ["RequestClipboard", "Start", "ConnectToEIS"].contains(&member.as_str())
            })
            .collect();
        assert_eq!(order, ["RequestClipboard", "Start", "ConnectToEIS"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_request_subscribes_to_its_response_before_the_call() {
        let (bus, log) = fake_bus::serve(fake_bus::portal(Portal::default()));
        let wants = Wants {
            input: true,
            clipboard: false,
        };
        let _started = start(bus, &fake_bus::settings(), wants).unwrap();
        let messages = log.messages();
        let position = |member: &str| {
            messages
                .iter()
                .position(|message| message.member.as_deref() == Some(member))
        };
        let create = position("CreateSession").unwrap();
        let first_match = messages.iter().position(|message| {
            message.member.as_deref() == Some("AddMatch")
                && message
                    .arg(0)
                    .and_then(Value::as_str)
                    .is_some_and(|rule| rule.contains("Response"))
        });
        assert!(first_match.unwrap() < create);
        assert!(log.calls("RequestClipboard").is_empty());
    }

    #[test]
    fn a_cancelled_dialog_is_not_permitted_and_closes_the_session() {
        let portal = Portal {
            start: CANCELLED,
            ..Portal::default()
        };
        let (bus, log) = fake_bus::serve(fake_bus::portal(portal));
        let error = start(bus, &fake_bus::settings(), EVERYTHING).err().unwrap();
        assert!(matches!(
            error,
            Error::NotPermitted(Permission::RemoteDesktop)
        ));
        assert!(fake_bus::eventually(&log, |messages| {
            messages.iter().any(|message| {
                message.member.as_deref() == Some("Close")
                    && message
                        .path
                        .as_deref()
                        .is_some_and(|path| path.contains("/session/"))
            })
        }));
    }

    #[test]
    fn a_bus_that_ends_before_the_dialog_is_answered_is_disconnected() {
        let portal = Portal {
            end: End::HangUpAtStart,
            ..Portal::default()
        };
        let (bus, _log) = fake_bus::serve(fake_bus::portal(portal));
        let error = start(bus, &fake_bus::settings(), EVERYTHING).err().unwrap();
        assert!(matches!(error, Error::Disconnected(_)), "{error:?}");
    }

    #[test]
    fn another_failure_of_the_dialog_is_a_protocol_error() {
        let portal = Portal {
            start: 2,
            ..Portal::default()
        };
        let (bus, _log) = fake_bus::serve(fake_bus::portal(portal));
        let error = start(bus, &fake_bus::settings(), EVERYTHING).err().unwrap();
        assert!(matches!(error, Error::Protocol(_)));
    }

    #[test]
    fn each_persist_choice_asks_for_its_persist_mode() {
        let modes = [
            (Persist::Never, 0),
            (Persist::WhileRunning, 1),
            (Persist::UntilRevoked, 2),
        ];
        for (persist, mode) in modes {
            let (bus, log) = fake_bus::serve(fake_bus::portal(Portal::default()));
            let settings = Settings {
                persist,
                ..fake_bus::settings()
            };
            let _started = start(bus, &settings, EVERYTHING).unwrap();
            let asked = select_option(&log, "persist_mode");
            assert_eq!(asked.as_ref().and_then(Value::as_u32), Some(mode));
        }
    }

    #[test]
    fn a_permission_not_kept_until_revoked_neither_reads_nor_writes_the_token() {
        let dir = scratch("not-kept");
        let file = dir.join("restore-token");
        for persist in [Persist::Never, Persist::WhileRunning] {
            fs::write(&file, "old-token").unwrap();
            let (bus, log) = fake_bus::serve(fake_bus::portal(Portal::default()));
            let _started = start(bus, &keeping(&file, persist), EVERYTHING).unwrap();
            assert_eq!(select_option(&log, "restore_token"), None, "{persist:?}");
            assert_eq!(fs::read_to_string(&file).unwrap(), "old-token");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unanswered_dialog_fails_once_the_portal_dialog_wait_is_over() {
        let portal = Portal {
            end: End::Unanswered,
            ..Portal::default()
        };
        let (bus, log) = fake_bus::serve(fake_bus::portal(portal));
        let settings = Settings {
            dialog: Duration::ZERO,
            ..fake_bus::settings()
        };
        let (result, ended) = mpsc::channel();
        std::thread::spawn(move || {
            let started = start(bus, &settings, EVERYTHING).map(drop);
            result.send(started).unwrap();
        });
        let error = ended.recv_timeout(timing::BUS_REPLY).unwrap().unwrap_err();
        assert!(matches!(
            error,
            Error::NotPermitted(Permission::RemoteDesktop)
        ));
        assert!(fake_bus::eventually(&log, |messages| {
            messages.iter().any(|message| {
                message.member.as_deref() == Some("Close")
                    && message
                        .path
                        .as_deref()
                        .is_some_and(|path| path.contains("/request/"))
            })
        }));
    }

    #[test]
    fn handles_name_the_sender_without_its_colon_and_dots() {
        let (bus, _log) = fake_bus::serve(|_, _| {});
        let path = object_path("request", &bus, "letme3");
        assert_eq!(path, "/org/freedesktop/portal/desktop/request/1_7/letme3");
    }
}
