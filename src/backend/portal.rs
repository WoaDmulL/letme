//! The session bus: the `RemoteDesktop` portal for input through EIS, the `Clipboard` portal on
//! the same session, and `KWin`'s scripting for focus on KDE. Values come from other processes,
//! so arithmetic on them is checked.
#![warn(clippy::arithmetic_side_effects)]

mod bus;
mod clipboard;
mod kwin;
mod remote_desktop;
mod token;

#[cfg(test)]
mod fake_bus;

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Clipboard, Focus, timing};
use crate::proto::dbus::address::{self, Endpoint};
use crate::proto::dbus::{Message, Value};
use crate::{Error, Permission, Persist, Result};
use bus::Bus;

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";
const CLIPBOARD: &str = "org.freedesktop.portal.Clipboard";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const KWIN: &str = "org.kde.KWin";
const PERMISSION_STORE: &str = "org.freedesktop.impl.portal.PermissionStore";
const PERMISSION_STORE_PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
/// The permission store's table for `RemoteDesktop` restore tokens, keyed by the token.
const REMOTE_DESKTOP_TABLE: &str = "remote-desktop";
const NOT_FOUND: &str = "org.freedesktop.portal.Error.NotFound";
/// The interface version that has `ConnectToEIS`.
const EIS_VERSION: u32 = 2;

/// What the portal backend needs from the environment and the caller's options.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    /// `DBUS_SESSION_BUS_ADDRESS`, as bytes.
    pub(crate) address: Vec<u8>,
    /// The file that keeps the restore token between runs.
    pub(crate) token_file: Option<PathBuf>,
    /// Where `KWin` scripts go, private to the user.
    pub(crate) script_dir: Option<PathBuf>,
    /// What EIS and `KWin` show for `letme`.
    pub(crate) app_name: String,
    pub(crate) persist: Persist,
    /// How long the user may take to answer the dialog.
    pub(crate) dialog: Duration,
    pub(crate) focus_wait: Duration,
}

impl Settings {
    fn endpoints(&self) -> Vec<Endpoint> {
        address::endpoints(&self.address)
    }

    fn connect(&self, timeout: Duration) -> Result<Bus> {
        Bus::connect(&self.endpoints(), timeout)
    }

    /// The token file, for a permission kept until revoked. The portal keeps a
    /// [`Persist::WhileRunning`] permission for the bus connection that asked, and `letme`
    /// connects again for each session, so its token would restore nothing.
    fn kept_token_file(&self) -> Option<&Path> {
        match self.persist {
            Persist::UntilRevoked => self.token_file.as_deref(),
            Persist::Never | Persist::WhileRunning => None,
        }
    }
}

/// What the session bus offers. Finding out asks for properties and names only, so it never
/// opens a dialog.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Offers {
    /// The `RemoteDesktop` portal can hand over an EIS connection.
    pub(crate) eis: bool,
    /// The `Clipboard` portal, which works on a remote desktop session.
    pub(crate) clipboard: bool,
    pub(crate) kwin: bool,
}

pub(crate) fn probe(settings: &Settings) -> Result<Offers> {
    let bus = settings.connect(timing::PORTAL_PROBE)?;
    let eis = version(&bus, REMOTE_DESKTOP)?.is_some_and(|version| version >= EIS_VERSION);
    let clipboard = eis && version(&bus, CLIPBOARD)?.is_some();
    let kwin = bus.has_owner(KWIN, timing::PORTAL_PROBE)?;
    Ok(Offers {
        eis,
        clipboard,
        kwin,
    })
}

/// The `version` property of a portal interface; `None` when the portal does not offer it.
fn version(bus: &Bus, interface: &str) -> Result<Option<u32>> {
    let get = Message::method_call(
        PORTAL,
        PORTAL_PATH,
        PROPERTIES,
        "Get",
        vec![Value::string(interface), Value::string("version")],
    );
    let reply = bus.call_for_reply(&get, timing::PORTAL_PROBE)?;
    if reply.error_name().is_some() {
        return Ok(None);
    }
    Ok(reply.message.arg(0).and_then(Value::as_u32))
}

/// What a session should give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wants {
    pub(crate) input: bool,
    pub(crate) clipboard: bool,
}

/// The remote desktop session ends when `session` is dropped.
pub(crate) struct Started {
    pub(crate) eis: Option<OwnedFd>,
    pub(crate) clipboard: Option<Box<dyn Clipboard>>,
    pub(crate) session: Box<dyn Send>,
}

/// Starts a remote desktop session, which can open the portal's dialog. Cancelling the dialog
/// is [`Error::NotPermitted`].
pub(crate) fn start(settings: &Settings, wants: Wants) -> Result<Started> {
    let bus = settings.connect(timing::BUS_REPLY)?;
    if wants.input && !bus.passes_fds() {
        let message = "the session bus does not pass file descriptors, which EIS needs";
        return Err(Error::Connect(std::io::Error::other(message)));
    }
    remote_desktop::start(bus, settings, wants)
}

/// A clipboard read may start a session only where the restore token lets the portal skip its
/// dialog: reading must not ask the user for remote control.
pub(crate) fn read_may_start(settings: &Settings) -> Result<()> {
    let refused = Error::NotPermitted(Permission::RemoteDesktop);
    let Some(token) = settings.kept_token_file().and_then(token::read) else {
        return Err(refused);
    };
    let bus = settings.connect(timing::BUS_REPLY)?;
    if is_kept(&bus, &token)? {
        Ok(())
    } else {
        Err(refused)
    }
}

/// Whether the permission store still holds `token`. The portal looks the token up there, and
/// without the entry, revoked or used by a session that never started, it opens its dialog. The
/// entry's app id is the portal's to check: `letme` cannot know which one the portal gives it.
/// A store out of reach, as in a sandbox, leaves the token file to decide.
fn is_kept(bus: &Bus, token: &str) -> Result<bool> {
    let lookup = Message::method_call(
        PERMISSION_STORE,
        PERMISSION_STORE_PATH,
        PERMISSION_STORE,
        "Lookup",
        vec![Value::string(REMOTE_DESKTOP_TABLE), Value::string(token)],
    );
    let reply = bus.call_for_reply(&lookup, timing::BUS_REPLY)?;
    Ok(match reply.error_name() {
        Some(NOT_FOUND) => false,
        Some(_) => true,
        None => reply
            .message
            .arg(0)
            .and_then(Value::items)
            .is_some_and(|apps| !apps.is_empty()),
    })
}

pub(crate) fn kwin_focus(settings: &Settings) -> Option<Box<dyn Focus>> {
    let focus = kwin::KwinFocus::new(settings)?;
    Some(Box::new(focus))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::dbus::Kind;

    fn store(answer: fn(&Message, &fake_bus::Peer)) -> Bus {
        let (bus, _log) = fake_bus::serve(move |call, peer| {
            if call.kind == Kind::MethodCall && call.member.as_deref() == Some("Lookup") {
                answer(call, peer);
            }
        });
        bus
    }

    fn app_allowed(call: &Message, peer: &fake_bus::Peer) {
        let apps = Value::Array {
            element: "{sas}".to_owned(),
            items: vec![Value::DictEntry(Box::new((
                Value::string(""),
                Value::strings(&["yes"]),
            )))],
        };
        peer.reply(call, vec![apps, Value::variant(Value::Uint32(0))]);
    }

    #[test]
    fn a_token_the_permission_store_keeps_lets_a_read_start_a_session() {
        assert!(is_kept(&store(app_allowed), "letme_1").unwrap());
    }

    #[test]
    fn a_token_the_permission_store_lost_lets_no_read_start_a_session() {
        let bus = store(|call, peer| peer.fail(call, NOT_FOUND));
        assert!(!is_kept(&bus, "letme_1").unwrap());
    }

    #[test]
    fn a_token_no_app_holds_lets_no_read_start_a_session() {
        let bus = store(|call, peer| {
            let apps = Value::Array {
                element: "{sas}".to_owned(),
                items: Vec::new(),
            };
            peer.reply(call, vec![apps, Value::variant(Value::Uint32(0))]);
        });
        assert!(!is_kept(&bus, "letme_1").unwrap());
    }

    #[test]
    fn kwin_focus_needs_a_directory_for_its_scripts() {
        let settings = fake_bus::settings();
        assert!(kwin_focus(&settings).is_none());
        let with_dir = Settings {
            script_dir: Some(PathBuf::from("/run/user/1000")),
            ..settings
        };
        assert!(kwin_focus(&with_dir).is_some());
    }

    #[test]
    fn a_read_starts_no_session_with_a_permission_that_is_not_kept() {
        let dir = std::env::temp_dir().join(format!("letme-portal-{}", std::process::id()));
        let file = dir.join("restore-token");
        token::save(&file, Some("old-token")).unwrap();
        let kept = Settings {
            token_file: Some(file.clone()),
            ..fake_bus::settings()
        };
        let reached_for_the_bus = read_may_start(&kept);
        assert!(matches!(reached_for_the_bus, Err(Error::Connect(_))));
        for persist in [Persist::Never, Persist::WhileRunning] {
            let settings = Settings {
                persist,
                ..kept.clone()
            };
            let refused = read_may_start(&settings);
            assert!(
                matches!(refused, Err(Error::NotPermitted(Permission::RemoteDesktop))),
                "{persist:?}: {refused:?}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_permission_store_out_of_reach_leaves_the_token_file_to_decide() {
        let bus = store(|call, peer| peer.fail(call, "org.freedesktop.DBus.Error.ServiceUnknown"));
        assert!(is_kept(&bus, "letme_1").unwrap());
    }
}
