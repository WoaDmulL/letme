//! Focus on KDE. `KWin` gives clients no way to activate another client's window, but it runs
//! scripts it is handed over the session bus: `loadScript` reads a file, `run` starts it. The
//! script finds the window, activates it, and calls a method on `letme`'s connection with the
//! result, as kdotool does.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use super::bus::{Bus, UNKNOWN_METHOD, unreadable};
use super::{KWIN, Settings};
use crate::api::WindowMatch;
use crate::backend::{Focus, timing};
use crate::proto::dbus::{Message, Rule, Value};
use crate::{Error, ProtocolError, Result, Window};

const SCRIPTING_PATH: &str = "/Scripting";
const SCRIPTING: &str = "org.kde.kwin.Scripting";
const SCRIPT: &str = "org.kde.kwin.Script";
/// The method the script calls on `letme`'s connection.
const RESULT: &str = "result";
const UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";

pub(crate) struct KwinFocus {
    settings: Settings,
    script_dir: PathBuf,
}

impl KwinFocus {
    /// `None` without a directory for the scripts.
    pub(super) fn new(settings: &Settings) -> Option<Self> {
        let script_dir = settings.script_dir.clone()?;
        Some(Self {
            settings: settings.clone(),
            script_dir,
        })
    }

    /// `KWin` reads the file after `run` returns, so the file stays until the script has
    /// reported.
    fn focus_with(&self, bus: &Bus, window: &Window) -> Result<()> {
        let results = bus.messages(Rule::method_call("/", RESULT), Some(KWIN))?;
        let name = plugin_name(&self.settings.app_name, bus.unique_name());
        let file = self.script_dir.join(format!("{name}.js"));
        write_script(&file, &script(bus.unique_name(), &window.0))?;
        let wait_for_it = |()| wait(bus, &results, window, self.settings.focus_wait);
        let outcome = run(bus, &file, &name).and_then(wait_for_it);
        let _still_loaded = unload(bus, &name);
        let _file_stays = fs::remove_file(&file);
        outcome
    }
}

impl Focus for KwinFocus {
    fn focus(&mut self, window: Window) -> Result<()> {
        let bus = self.settings.connect(timing::BUS_REPLY)?;
        self.focus_with(&bus, &window)
    }
}

/// A plugin name `KWin` has not seen: the connection's unique name is new each time. It is also
/// the script's file name, so each character but an ASCII letter, digit or `-` is `_`.
fn plugin_name(app_name: &str, unique_name: &str) -> String {
    format!("{app_name}-focus{unique_name}")
        .chars()
        .map(|char| {
            if char.is_ascii_alphanumeric() || char == '-' {
                char
            } else {
                '_'
            }
        })
        .collect()
}

/// Only the user may read the script: it holds the title or class `letme` looks for.
fn write_script(file: &Path, text: &str) -> Result<()> {
    let written = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)
        .and_then(|mut writer| writer.write_all(text.as_bytes()));
    written.map_err(|error| {
        Error::Protocol(ProtocolError::caused_by(
            "cannot write the KWin script",
            error,
        ))
    })
}

/// Loads and starts the script. `KWin` 6 serves a loaded script at `/Scripting/Script<id>`,
/// `KWin` 5 at `/<id>`.
fn run(bus: &Bus, file: &Path, name: &str) -> Result<()> {
    let path = file.to_str().ok_or_else(unreadable)?;
    let load = kwin_call(
        SCRIPTING_PATH,
        SCRIPTING,
        "loadScript",
        vec![Value::string(path), Value::string(name)],
    );
    let reply = bus.call(&load, timing::BUS_REPLY)?;
    let id = reply
        .message
        .arg(0)
        .and_then(Value::as_i32)
        .ok_or_else(unreadable)?;
    if id < 0 {
        let message = format!("KWin did not load the script {name}");
        return Err(Error::Protocol(ProtocolError::new(message)));
    }
    let run_at = |object: &str| kwin_call(object, SCRIPT, "run", Vec::new());
    let started = bus.call_for_reply(
        &run_at(&format!("{SCRIPTING_PATH}/Script{id}")),
        timing::BUS_REPLY,
    )?;
    if let Some(UNKNOWN_OBJECT | UNKNOWN_METHOD) = started.error_name() {
        return bus
            .call(&run_at(&format!("/{id}")), timing::BUS_REPLY)
            .map(drop);
    }
    started.or_error("run").map(drop)
}

/// The script says `missing`, or `found` and then `activated` once `KWin` has activated the
/// window within `focus_wait`, or `activated` at once.
fn wait(
    bus: &Bus,
    results: &Receiver<Message>,
    window: &Window,
    focus_wait: Duration,
) -> Result<()> {
    match next_result(bus, results, timing::BUS_REPLY)?.as_deref() {
        Some("activated") => return Ok(()),
        Some("missing") => return Err(Error::NoWindow(window.clone())),
        Some("found") => {}
        Some(_) | None => {
            let message = "the KWin script did not report a result";
            return Err(Error::Protocol(ProtocolError::new(message)));
        }
    }
    match next_result(bus, results, focus_wait)?.as_deref() {
        Some("activated") => Ok(()),
        Some(_) | None => Err(Error::NotActivated(window.clone())),
    }
}

/// The next result the script sent, answered so its call does not wait; `None` after `timeout`.
fn next_result(
    bus: &Bus,
    results: &Receiver<Message>,
    timeout: Duration,
) -> Result<Option<String>> {
    let Ok(call) = results.recv_timeout(timeout) else {
        return Ok(None);
    };
    bus.send_only(&Message::method_return(&call, Vec::new()))?;
    Ok(call.arg(0).and_then(Value::as_str).map(str::to_owned))
}

fn unload(bus: &Bus, name: &str) -> Result<()> {
    let call = kwin_call(
        SCRIPTING_PATH,
        SCRIPTING,
        "unloadScript",
        vec![Value::string(name)],
    );
    bus.call(&call, timing::BUS_REPLY).map(drop)
}

fn kwin_call(path: &str, interface: &str, member: &str, arguments: Vec<Value>) -> Message {
    Message::method_call(KWIN, path, interface, member, arguments)
}

/// The script. It matches as the other backends do: a title that contains the text, a class
/// equal in any case to the window's resource class, resource name or desktop file name, or the
/// process id. It searches from the top of the stack, and skips docks, panels and the desktop.
fn script(unique_name: &str, wanted: &WindowMatch) -> String {
    let (kind, value) = match wanted {
        WindowMatch::Title(title) => ("title", js_string(title)),
        WindowMatch::Class(class) => ("class", js_string(class)),
        WindowMatch::Pid(pid) => ("pid", pid.to_string()),
    };
    let bus = js_string(unique_name);
    format!(
        r#"(function () {{
    var kind = "{kind}";
    var wanted = {value};
    function report(result) {{
        callDBus({bus}, "/", "", "{RESULT}", result);
    }}
    function isClass(name) {{
        return String(name).toLowerCase() === String(wanted).toLowerCase();
    }}
    function matches(w) {{
        if (w.specialWindow) return false;
        if (kind === "title") return String(w.caption).indexOf(wanted) !== -1;
        if (kind === "class") {{
            return isClass(w.resourceClass) || isClass(w.resourceName)
                || isClass(w.desktopFileName);
        }}
        return w.pid === wanted;
    }}
    var six = typeof workspace.windowList === "function";
    var windows = six ? workspace.windowList() : workspace.clientList();
    var found = null;
    for (var i = windows.length - 1; i >= 0 && found === null; i--) {{
        if (matches(windows[i])) found = windows[i];
    }}
    if (found === null) {{
        report("missing");
        return;
    }}
    var active = function () {{
        return (six ? workspace.activeWindow : workspace.activeClient) === found;
    }};
    var activated = six ? workspace.windowActivated : workspace.clientActivated;
    activated.connect(function () {{
        if (active()) report("activated");
    }});
    if (six) workspace.activeWindow = found; else workspace.activeClient = found;
    report(active() ? "activated" : "found");
}})();
"#
    )
}

/// `text` as a JavaScript string literal.
fn js_string(text: &str) -> String {
    let mut literal = String::with_capacity(text.len().saturating_add(2));
    literal.push('"');
    for char in text.chars() {
        match char {
            '"' => literal.push_str("\\\""),
            '\\' => literal.push_str("\\\\"),
            '\u{0}'..='\u{1f}' | '\u{2028}' | '\u{2029}' | '\u{7f}' => {
                literal.extend(char.escape_unicode());
            }
            _ => literal.push(char),
        }
    }
    literal.push('"');
    literal
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_string_cannot_end_the_literal_or_the_line() {
        assert_eq!(js_string(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(js_string("x\ny\u{2028}"), r#""x\u{a}y\u{2028}""#);
        assert_eq!(js_string("é"), "\"é\"");
    }

    #[test]
    fn the_script_reports_to_the_connection_that_loaded_it() {
        let text = script(":1.42", &WindowMatch::Title("Inbox \"1\"".to_owned()));
        assert!(text.contains(r#"callDBus(":1.42", "/", "", "result", result);"#));
        assert!(text.contains(r#"var wanted = "Inbox \"1\"";"#));
        let pid = script(":1.42", &WindowMatch::Pid(7));
        assert!(pid.contains("var kind = \"pid\";\n    var wanted = 7;"));
    }

    use super::super::fake_bus::{self, CLIENT, Log};
    use crate::proto::dbus::Kind;

    /// A `KWin` whose script reports `results` once it runs.
    fn kwin(results: &'static [&'static str]) -> (Bus, Log) {
        fake_bus::serve(move |call, peer| match call.member.as_deref() {
            Some("loadScript") => peer.reply(call, vec![Value::Int32(3)]),
            Some("run") => {
                peer.reply(call, Vec::new());
                for result in results {
                    let mut report =
                        Message::method_call(CLIENT, "/", "", RESULT, vec![Value::string(*result)]);
                    report.interface = None;
                    peer.send(report, &[]);
                }
            }
            Some("unloadScript") => peer.reply(call, vec![Value::Bool(true)]),
            _ => {}
        })
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("letme-kwin-{}-{name}", std::process::id()));
        let _fresh = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn focus_in(dir: &Path) -> KwinFocus {
        let settings = Settings {
            script_dir: Some(dir.to_owned()),
            ..fake_bus::settings()
        };
        KwinFocus::new(&settings).unwrap()
    }

    #[test]
    fn an_activated_window_is_focused_and_the_script_is_cleaned_up() {
        let dir = scratch("activated");
        let (bus, log) = kwin(&["found", "activated"]);
        focus_in(&dir)
            .focus_with(&bus, &Window::class("org.kde.kate"))
            .unwrap();
        let load = &log.calls("loadScript")[0];
        let file = load.arg(0).and_then(Value::as_str).unwrap();
        assert!(file.starts_with(dir.to_str().unwrap()));
        assert!(!Path::new(file).exists());
        assert_eq!(
            log.calls("run")[0].path.as_deref(),
            Some("/Scripting/Script3")
        );
        assert_eq!(log.calls("unloadScript").len(), 1);
        let answered = log
            .messages()
            .into_iter()
            .filter(|message| message.kind == Kind::MethodReturn)
            .count();
        assert_eq!(answered, 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_match_is_no_window_and_a_refusal_is_not_activated() {
        let dir = scratch("refused");
        let (none, _) = kwin(&["missing"]);
        let missing = focus_in(&dir)
            .focus_with(&none, &Window::title("Nothing"))
            .unwrap_err();
        assert!(matches!(missing, Error::NoWindow(_)));
        let (refusing, _) = kwin(&["found"]);
        let refused = focus_in(&dir)
            .focus_with(&refusing, &Window::title("Kate"))
            .unwrap_err();
        assert!(matches!(refused, Error::NotActivated(_)));
        fs::remove_dir_all(dir).unwrap();
    }

    /// A `KWin` whose `run` gives `error` at `/Scripting/Script3` and runs the script at `/3`.
    fn kwin_5(error: &'static str) -> (Bus, Log) {
        fake_bus::serve(move |call, peer| match call.member.as_deref() {
            Some("loadScript") => peer.reply(call, vec![Value::Int32(3)]),
            Some("run") if call.path.as_deref() == Some("/3") => {
                peer.reply(call, Vec::new());
                let mut report =
                    Message::method_call(CLIENT, "/", "", RESULT, vec![Value::string("activated")]);
                report.interface = None;
                peer.send(report, &[]);
            }
            Some("run") => peer.fail(call, error),
            Some("unloadScript") => peer.reply(call, vec![Value::Bool(true)]),
            _ => {}
        })
    }

    #[test]
    fn kwin_5_runs_the_script_where_kwin_6_has_no_object() {
        let dir = scratch("kwin-5");
        let (bus, log) = kwin_5("org.freedesktop.DBus.Error.UnknownObject");
        focus_in(&dir)
            .focus_with(&bus, &Window::title("Kate"))
            .unwrap();
        assert_eq!(log.calls("run").len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn another_failure_to_run_the_script_is_not_retried_at_the_kwin_5_path() {
        let dir = scratch("run-refused");
        let (bus, log) = kwin_5("org.freedesktop.DBus.Error.AccessDenied");
        let error = focus_in(&dir)
            .focus_with(&bus, &Window::title("Kate"))
            .unwrap_err();
        assert!(error.to_string().contains("AccessDenied"), "{error}");
        assert_eq!(log.calls("run").len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_script_matches_a_class_in_any_case_and_a_title_in_its_own() {
        let text = script(":1.42", &WindowMatch::Class("Org.KDE.Kate".to_owned()));
        assert!(text.contains(r#"var wanted = "Org.KDE.Kate";"#));
        let lowered = "String(name).toLowerCase() === String(wanted).toLowerCase()";
        assert!(text.contains(lowered), "{text}");
        for field in ["resourceClass", "resourceName", "desktopFileName"] {
            assert!(text.contains(&format!("isClass(w.{field})")), "{field}");
        }
        assert!(text.contains("String(w.caption).indexOf(wanted) !== -1"));
    }

    #[test]
    fn a_plugin_name_is_new_for_each_connection() {
        assert_eq!(plugin_name("letme", ":1.42"), "letme-focus_1_42");
    }

    #[test]
    fn the_script_file_is_named_after_the_app_as_one_file_name() {
        let dir = scratch("named");
        let (bus, log) = kwin(&["activated"]);
        let settings = Settings {
            script_dir: Some(dir.clone()),
            app_name: "notes/sync".to_owned(),
            ..fake_bus::settings()
        };
        let focus = KwinFocus::new(&settings).unwrap();
        focus.focus_with(&bus, &Window::title("Kate")).unwrap();
        let load = &log.calls("loadScript")[0];
        let file = dir.join("notes_sync-focus_1_7.js");
        assert_eq!(load.arg(0).and_then(Value::as_str), file.to_str());
        assert_eq!(
            load.arg(1).and_then(Value::as_str),
            Some("notes_sync-focus_1_7")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
