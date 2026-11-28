use std::env;
#[cfg(all(unix, not(target_os = "macos")))]
use std::ffi::OsStr;
use std::ffi::OsString;
#[cfg(target_os = "linux")]
use std::io;
#[cfg(target_os = "linux")]
use std::os::unix::ffi::OsStrExt;
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixStream;
#[cfg(target_os = "linux")]
use std::path::Component;
#[cfg(all(unix, not(target_os = "macos")))]
use std::path::{Path, PathBuf};

use super::Backends;
#[cfg(target_os = "linux")]
use super::deferred::{Connected, Deferred};
#[cfg(target_os = "linux")]
use super::portal::{self, Wants};
#[cfg(target_os = "linux")]
use crate::Error;
use crate::{Combo, Modifier, Options, Result};

/// `LETME_UINPUT=1` turns on [`Options::uinput`].
const UINPUT_VARIABLE: &str = "LETME_UINPUT";

/// `LETME_UINPUT_KEYMAP=<file>` sets [`Options::uinput_keymap`].
const UINPUT_KEYMAP_VARIABLE: &str = "LETME_UINPUT_KEYMAP";

pub(crate) fn connect(options: &Options) -> Result<Backends> {
    #[cfg(all(unix, not(target_os = "macos")))]
    let wayland = wayland_display(env::var_os("WAYLAND_DISPLAY"));
    #[cfg(target_os = "linux")]
    if let Some(display) = &wayland {
        let socket = runtime_socket(display.into(), "WAYLAND_DISPLAY")?;
        let compositor = super::wayland::connect(&socket, options.focus_wait)?;
        let mut backends = with_libei(compositor, options);
        if let Some(settings) = portal_settings(&PortalEnvironment::read(), options) {
            add_session_bus(&mut backends, &settings);
        }
        return with_uinput(backends, options);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(settings) = x11_settings(wayland.as_deref(), env::var("DISPLAY").ok()) {
        return super::x11::connect(&settings, options.focus_wait, &options.paste_keys);
    }
    #[cfg(target_os = "macos")]
    let platform = Ok(super::macos::connect(options.focus_wait));
    #[cfg(target_os = "linux")]
    let platform = with_uinput(with_libei(Backends::default(), options), options);
    #[cfg(windows)]
    let platform = Ok(super::windows::connect(options.focus_wait));
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let platform = Ok(Backends::default());
    platform
}

pub(crate) fn options_from_env() -> Options {
    options_from(|name| env::var_os(name))
}

/// The options `get` gives, `get` being the environment's lookup. An empty
/// `LETME_UINPUT_KEYMAP` is unset.
fn options_from(get: impl Fn(&str) -> Option<OsString>) -> Options {
    let mut options = Options::default();
    if get(UINPUT_VARIABLE).is_some_and(|value| value == "1") {
        options = options.uinput(true);
    }
    if let Some(file) = get(UINPUT_KEYMAP_VARIABLE).filter(|file| !file.is_empty()) {
        options = options.uinput_keymap(file);
    }
    options
}

pub(crate) fn paste_combo() -> Combo {
    let modifier = if cfg!(target_os = "macos") {
        Modifier::Super
    } else {
        Modifier::Control
    };
    Combo::shortcut(modifier, 'v')
}

/// The keyboard and pointer of the EIS server `LIBEI_SOCKET` names, where `backends` has none:
/// GNOME and KDE offer no Wayland protocol for them. A server `letme` cannot reach adds nothing,
/// so a `LIBEI_SOCKET` left from a server that is gone leaves what the desktop offers.
#[cfg(target_os = "linux")]
fn with_libei(mut backends: Backends, options: &Options) -> Backends {
    if backends.keyboard.is_some() && backends.pointer.is_some() {
        return backends;
    }
    let Some(name) = env::var_os("LIBEI_SOCKET").filter(|name| !name.is_empty()) else {
        return backends;
    };
    let Ok(libei) = connect_libei(name.into(), options) else {
        return backends;
    };
    backends.keyboard = backends.keyboard.or(libei.keyboard);
    backends.pointer = backends.pointer.or(libei.pointer);
    backends
}

#[cfg(target_os = "linux")]
fn connect_libei(name: PathBuf, options: &Options) -> Result<Backends> {
    let socket = runtime_socket(name, "LIBEI_SOCKET")?;
    let stream = UnixStream::connect(socket).map_err(Error::Connect)?;
    super::ei::connect(stream, &options.app_name)
}

#[cfg(target_os = "linux")]
fn with_uinput(backends: Backends, options: &Options) -> Result<Backends> {
    with_uinput_at(backends, options, Path::new(super::uinput::DEVICE))
}

/// uinput only for a capability the desktop does not offer: a device there types through a
/// layout `letme` cannot read, and needs a permission the user gave.
#[cfg(target_os = "linux")]
fn with_uinput_at(backends: Backends, options: &Options, device: &Path) -> Result<Backends> {
    if !options.uinput {
        return Ok(backends);
    }
    let keymap = options.uinput_keymap.as_deref();
    let uinput = super::uinput::backends(device, &options.app_name, keymap)?;
    Ok(Backends {
        keyboard: backends.keyboard.or(uinput.keyboard),
        pointer: backends.pointer.or(uinput.pointer),
        ..backends
    })
}

/// An empty `WAYLAND_DISPLAY` is unset: `WAYLAND_DISPLAY= letme …` asks for X11.
#[cfg(all(unix, not(target_os = "macos")))]
fn wayland_display(value: Option<OsString>) -> Option<OsString> {
    value.filter(|display| !display.is_empty())
}

/// `WAYLAND_DISPLAY` and `LIBEI_SOCKET` name a socket in `XDG_RUNTIME_DIR`, or are the socket's
/// path itself.
#[cfg(target_os = "linux")]
fn runtime_socket(name: PathBuf, variable: &str) -> Result<PathBuf> {
    socket_in(name, variable, env::var_os("XDG_RUNTIME_DIR"))
}

#[cfg(target_os = "linux")]
fn socket_in(name: PathBuf, variable: &str, runtime_dir: Option<OsString>) -> Result<PathBuf> {
    if name.is_absolute() {
        return Ok(name);
    }
    let runtime_dir = runtime_dir.filter(|dir| !dir.is_empty()).ok_or_else(|| {
        let message = format!("{variable} names a socket, but XDG_RUNTIME_DIR is not set");
        Error::Connect(io::Error::new(io::ErrorKind::NotFound, message))
    })?;
    Ok(Path::new(&runtime_dir).join(name))
}

/// The variables the session bus backends need.
#[cfg(target_os = "linux")]
#[derive(Debug, Default)]
struct PortalEnvironment {
    bus_address: Option<OsString>,
    runtime_dir: Option<OsString>,
    state_home: Option<OsString>,
    home: Option<OsString>,
}

#[cfg(target_os = "linux")]
impl PortalEnvironment {
    fn read() -> Self {
        Self {
            bus_address: env::var_os("DBUS_SESSION_BUS_ADDRESS"),
            runtime_dir: env::var_os("XDG_RUNTIME_DIR"),
            state_home: env::var_os("XDG_STATE_HOME"),
            home: env::var_os("HOME"),
        }
    }
}

/// `None` without a session bus. Without `DBUS_SESSION_BUS_ADDRESS` the bus is
/// `$XDG_RUNTIME_DIR/bus`, as systemd and sd-bus have it. The restore token lives in the XDG
/// state directory, unless the options name its file; `KWin` scripts go in the runtime
/// directory, which only the user can read.
#[cfg(target_os = "linux")]
fn portal_settings(environment: &PortalEnvironment, options: &Options) -> Option<portal::Settings> {
    let absolute = |value: &Option<OsString>| {
        value
            .as_ref()
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let runtime_dir = absolute(&environment.runtime_dir);
    let address = match environment
        .bus_address
        .as_ref()
        .filter(|address| !address.is_empty())
    {
        Some(address) => address.as_bytes().to_vec(),
        None => bus_address(&runtime_dir.as_ref()?.join("bus")),
    };
    let state_dir = absolute(&environment.state_home)
        .or_else(|| absolute(&environment.home).map(|home| home.join(".local").join("state")));
    let token_file = options
        .token_file
        .clone()
        .or_else(|| default_token_file(&state_dir?, &options.app_name));
    Some(portal::Settings {
        address,
        token_file,
        script_dir: runtime_dir,
        app_name: options.app_name.clone(),
        persist: options.persist,
        dialog: options.portal_dialog,
        focus_wait: options.focus_wait,
    })
}

/// `<state_dir>/<app_name>/restore-token`, when `app_name` is one file name: another name could
/// put the token outside the state directory.
#[cfg(target_os = "linux")]
fn default_token_file(state_dir: &Path, app_name: &str) -> Option<PathBuf> {
    let mut components = Path::new(app_name).components();
    let one_name = matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    );
    one_name.then(|| state_dir.join(app_name).join("restore-token"))
}

/// A `unix:path=` address, with each byte the format reserves escaped.
#[cfg(target_os = "linux")]
fn bus_address(socket: &Path) -> Vec<u8> {
    let mut address = b"unix:path=".to_vec();
    for &byte in socket.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"-_/.\\*".contains(&byte) {
            address.push(byte);
        } else {
            address.extend_from_slice(format!("%{byte:02x}").as_bytes());
        }
    }
    address
}

/// Takes from the session bus each capability the Wayland protocols did not give: keyboard and
/// pointer through the `RemoteDesktop` portal and EIS, the clipboard through the `Clipboard`
/// portal, focus through `KWin`. The portal's session starts on first use.
#[cfg(target_os = "linux")]
fn add_session_bus(backends: &mut Backends, settings: &portal::Settings) {
    let complete = backends.keyboard.is_some()
        && backends.pointer.is_some()
        && backends.clipboard.is_some()
        && backends.focus.is_some();
    if complete {
        return;
    }
    let Ok(offers) = portal::probe(settings) else {
        return;
    };
    let wants = Wants {
        input: offers.eis && (backends.keyboard.is_none() || backends.pointer.is_none()),
        clipboard: offers.clipboard && backends.clipboard.is_none(),
    };
    if wants.input || wants.clipboard {
        let deferred = remote_desktop(settings.clone(), wants);
        if wants.input {
            backends.keyboard.get_or_insert_with(|| deferred.keyboard());
            backends.pointer.get_or_insert_with(|| deferred.pointer());
        }
        if wants.clipboard {
            let guarded = settings.clone();
            let clipboard = deferred.clipboard(move || portal::read_may_start(&guarded));
            backends.clipboard = Some(clipboard);
        }
    }
    if offers.kwin && backends.focus.is_none() {
        backends.focus = portal::kwin_focus(settings);
    }
}

/// One remote desktop session for the keyboard, pointer and clipboard. The keyboard and pointer
/// come from the libei backend, on the EIS connection the session hands over.
#[cfg(target_os = "linux")]
fn remote_desktop(settings: portal::Settings, wants: Wants) -> Deferred {
    Deferred::new(move || {
        let started = portal::start(&settings, wants)?;
        let mut backends = match started.eis {
            Some(eis) => super::ei::connect(UnixStream::from(eis), &settings.app_name)?,
            None => Backends::default(),
        };
        backends.clipboard = started.clipboard;
        Ok(Connected {
            backends,
            keep: started.session,
        })
    })
}

/// X11 only in an X11 session. A Wayland session's `DISPLAY` is `XWayland`, which reaches only the
/// X11 apps: typing there would miss every Wayland window without an error.
#[cfg(all(unix, not(target_os = "macos")))]
fn x11_settings(wayland: Option<&OsStr>, display: Option<String>) -> Option<super::x11::Settings> {
    if wayland.is_some() {
        return None;
    }
    let display = display.filter(|display| !display.is_empty())?;
    let authority = env::var_os("XAUTHORITY")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(".Xauthority")));
    Some(super::x11::Settings {
        display,
        authority,
        hostname: hostname(),
    })
}

#[cfg(all(unix, not(target_os = "macos")))]
fn hostname() -> Vec<u8> {
    let read = |path| std::fs::read(path).ok();
    let mut name = read("/proc/sys/kernel/hostname")
        .or_else(|| read("/etc/hostname"))
        .unwrap_or_default();
    name.truncate(name.trim_ascii_end().len());
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_turns_on_uinput_and_names_its_keymap() {
        let environment = |uinput: &'static str, keymap: &'static str| {
            move |name: &str| match name {
                UINPUT_VARIABLE => Some(OsString::from(uinput)),
                UINPUT_KEYMAP_VARIABLE => Some(OsString::from(keymap)),
                _ => None,
            }
        };
        let options = options_from(environment("1", "/keymaps/de.xkb"));
        assert!(options.uinput);
        let keymap = options
            .uinput_keymap
            .as_deref()
            .and_then(|file| file.to_str());
        assert_eq!(keymap, Some("/keymaps/de.xkb"));
        let off = options_from(environment("yes", ""));
        assert!(!off.uinput && off.uinput_keymap.is_none());
        let unset = options_from(|_: &str| None);
        assert!(!unset.uinput && unset.uinput_keymap.is_none());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn an_empty_wayland_display_leaves_the_session_to_x11() {
        let display = Some(":1".to_owned());
        let empty = wayland_display(Some(OsString::new()));
        assert!(x11_settings(empty.as_deref(), display.clone()).is_some());
        let named = wayland_display(Some("wayland-1".into()));
        assert!(x11_settings(named.as_deref(), display).is_none());
    }

    #[cfg(target_os = "linux")]
    fn uinput_on(backends: Backends, options: &Options) -> Result<Backends> {
        with_uinput_at(backends, options, Path::new(super::super::uinput::DEVICE))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn uinput_fills_only_what_the_desktop_lacks_and_only_when_asked() {
        let off = uinput_on(Backends::default(), &Options::default()).unwrap();
        assert!(off.keyboard.is_none());
        let options = Options::default().uinput(true);
        let filled = uinput_on(Backends::default(), &options).unwrap();
        assert!(filled.keyboard.is_some() && filled.pointer.is_some());
        assert!(filled.focus.is_none() && filled.clipboard.is_none());
        let log = crate::backend::fake::Log::default();
        let mut kept = uinput_on(crate::backend::fake::backends(&log), &options).unwrap();
        let keyboard = kept.keyboard.as_deref_mut().unwrap();
        keyboard
            .key(crate::Key::Char('a'), crate::backend::Direction::Press)
            .unwrap();
        assert_eq!(log.events().len(), 1);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_uinput_keymap_that_cannot_be_read_fails_the_connect_only_with_uinput_on() {
        let options = Options::default().uinput_keymap("/nonexistent/de.xkb");
        assert!(uinput_on(Backends::default(), &options).is_ok());
        let result = uinput_on(Backends::default(), &options.uinput(true));
        assert!(matches!(result, Err(Error::Keymap { .. })));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_eis_server_is_told_the_app_name() {
        use super::super::ei::fake_server::{self, Reply, Setup};
        let dir = env::temp_dir().join(format!("letme-select-{}", std::process::id()));
        let _fresh = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("eis-0");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            fake_server::serve_on(stream, Setup::default(), |_, _| Reply::default())
        });
        let options = Options::default().app_name("notes-sync");
        let backends = connect_libei(socket, &options).unwrap();
        assert!(backends.keyboard.is_some());
        let requests = server.join().unwrap().requests();
        let name = requests.iter().find(|request| request.is(0, 3)).unwrap();
        assert_eq!(name.args().string().as_deref(), Some("notes-sync"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wayland_display_name_is_a_socket_in_the_runtime_dir() {
        let runtime_dir = Some("/run/user/1000".into());
        let socket = socket_in("wayland-1".into(), "WAYLAND_DISPLAY", runtime_dir).unwrap();
        assert_eq!(socket, Path::new("/run/user/1000/wayland-1"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wayland_display_path_is_the_socket() {
        let socket = socket_in("/tmp/sway/wayland-1".into(), "WAYLAND_DISPLAY", None).unwrap();
        assert_eq!(socket, Path::new("/tmp/sway/wayland-1"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_session_bus_defaults_to_the_runtime_dir() {
        let environment = PortalEnvironment {
            runtime_dir: Some("/run/user/1000".into()),
            home: Some("/home/me".into()),
            ..PortalEnvironment::default()
        };
        let settings = portal_settings(&environment, &Options::default()).unwrap();
        assert_eq!(settings.address, b"unix:path=/run/user/1000/bus");
        let token = Path::new("/home/me/.local/state/letme/restore-token");
        assert_eq!(settings.token_file.as_deref(), Some(token));
        assert_eq!(
            settings.script_dir.as_deref(),
            Some(Path::new("/run/user/1000"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_bus_address_and_state_home_come_from_the_environment() {
        let environment = PortalEnvironment {
            bus_address: Some("unix:abstract=/tmp/dbus-1".into()),
            state_home: Some("/state".into()),
            home: Some("/home/me".into()),
            ..PortalEnvironment::default()
        };
        let settings = portal_settings(&environment, &Options::default()).unwrap();
        assert_eq!(settings.address, b"unix:abstract=/tmp/dbus-1");
        let token = Path::new("/state/letme/restore-token");
        assert_eq!(settings.token_file.as_deref(), Some(token));
        assert_eq!(settings.script_dir, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn without_a_session_bus_nothing_is_added() {
        let options = Options::default();
        assert!(portal_settings(&PortalEnvironment::default(), &options).is_none());
        let relative = PortalEnvironment {
            runtime_dir: Some("run".into()),
            ..PortalEnvironment::default()
        };
        assert!(portal_settings(&relative, &options).is_none());
    }

    #[cfg(target_os = "linux")]
    fn settings_for(options: &Options) -> portal::Settings {
        let environment = PortalEnvironment {
            runtime_dir: Some("/run/user/1000".into()),
            home: Some("/home/me".into()),
            ..PortalEnvironment::default()
        };
        portal_settings(&environment, options).unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_default_token_file_is_in_a_directory_named_after_the_app() {
        let named = settings_for(&Options::default().app_name("notes-sync")).token_file;
        let expected = Path::new("/home/me/.local/state/notes-sync/restore-token");
        assert_eq!(named.as_deref(), Some(expected));
        for name in ["../elsewhere", "/etc", "", "a/b"] {
            let token = settings_for(&Options::default().app_name(name)).token_file;
            assert_eq!(token, None, "{name:?}");
        }
        let chosen = Options::default()
            .app_name("../x")
            .token_file("/keep/token");
        let token = settings_for(&chosen).token_file;
        assert_eq!(token.as_deref(), Some(Path::new("/keep/token")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_portal_settings_carry_the_options() {
        let options = Options::default()
            .app_name("notes-sync")
            .persist(crate::Persist::Never)
            .portal_dialog(std::time::Duration::ZERO)
            .focus_wait(std::time::Duration::ZERO);
        let environment = PortalEnvironment {
            runtime_dir: Some("/run/user/1000".into()),
            ..PortalEnvironment::default()
        };
        let settings = portal_settings(&environment, &options).unwrap();
        assert_eq!(settings.app_name, "notes-sync");
        assert_eq!(settings.persist, crate::Persist::Never);
        assert_eq!(settings.dialog, std::time::Duration::ZERO);
        assert_eq!(settings.focus_wait, std::time::Duration::ZERO);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_bus_path_escapes_the_bytes_an_address_reserves() {
        let address = bus_address(Path::new("/run/a,b;c=d %"));
        assert_eq!(address, b"unix:path=/run/a%2cb%3bc%3dd%20%25");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_wayland_display_name_without_a_runtime_dir_cannot_connect() {
        let error = socket_in("wayland-1".into(), "WAYLAND_DISPLAY", None).unwrap_err();
        assert!(matches!(error, Error::Connect(_)));
        let reason = std::error::Error::source(&error).unwrap().to_string();
        assert!(reason.starts_with("WAYLAND_DISPLAY names a socket"));
    }
}
