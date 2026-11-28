#![forbid(unsafe_code)]
#![expect(
    clippy::unwrap_used,
    reason = "a test helper fails the test when the binary cannot start"
)]

use std::process::{Command, Output, Stdio};

fn letme(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_letme"))
        .args(args)
        .env("LETME_BACKEND", "none")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn help_prints_the_usage_and_succeeds() {
    let output = letme(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("usage: letme"));
}

#[test]
fn version_prints_the_version_and_succeeds() {
    for flag in ["--version", "-V"] {
        let output = letme(&[flag]);
        assert!(output.status.success(), "{}", stderr(&output));
        let expected = format!("letme {}\n", env!("CARGO_PKG_VERSION"));
        assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
    }
}

#[test]
fn arguments_that_match_no_command_print_the_usage_and_exit_2() {
    for args in [&[][..], &["bogus"], &["type"], &["focus", "firefox"]] {
        let output = letme(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(stderr(&output).starts_with("usage: letme"), "{args:?}");
    }
}

#[test]
fn wrong_values_name_the_value_and_exit_2() {
    let cases = [
        (
            &["move", "1.5", "2"][..],
            r#"not a valid number: "1.5" (invalid digit found in string)"#,
        ),
        (
            &["focus", "--pid", "5000000000"],
            r#"not a valid number: "5000000000" (number too large to fit in target type)"#,
        ),
        (&["press", "ctrl+"], r#"not a key combination: "ctrl+""#),
        (&["click", "wheel"], r#"not a mouse button: "wheel""#),
    ];
    for (args, message) in cases {
        let output = letme(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(stderr(&output), format!("letme: {message}\n"));
    }
}

#[test]
fn without_a_backend_every_command_names_the_capability_and_exits_1() {
    let cases = [
        (&["type", "hi"][..], "keyboard"),
        (&["press", "ctrl+t"], "keyboard"),
        (&["control", "ctrl+t"], "keyboard"),
        (&["paste", "hi"], "clipboard"),
        (&["paste", "--keys", "ctrl+shift+v", "hi"], "clipboard"),
        (&["insert", "hi"], "keyboard"),
        (&["move", "1", "2"], "pointer"),
        (&["click"], "pointer"),
        (&["focus", "--class", "firefox"], "window focus"),
        (&["copy"], "clipboard"),
        (&["copy", "--foreground"], "clipboard"),
        (&["read"], "clipboard"),
    ];
    for (args, capability) in cases {
        let output = letme(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let expected = format!("letme: this desktop offers no way to control the {capability}\n");
        assert_eq!(stderr(&output), expected);
    }
}

#[cfg(target_os = "linux")]
fn letme_writing_to_a_full_disk(args: &[&str], stream: &str) -> Output {
    let full = || Stdio::from(std::fs::File::create("/dev/full").unwrap());
    let mut command = Command::new(env!("CARGO_BIN_EXE_letme"));
    command
        .args(args)
        .env("LETME_BACKEND", "none")
        .stdin(Stdio::null());
    if stream == "stdout" {
        command.stdout(full());
    } else {
        command.stderr(full());
    }
    command.output().unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_stdout_write_is_reported_not_a_crash() {
    let output = letme_writing_to_a_full_disk(&["--help"], "stdout");
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).starts_with("letme: cannot write stdout: "));
}

#[cfg(target_os = "linux")]
#[test]
fn a_failed_error_report_keeps_the_exit_code() {
    let output = letme_writing_to_a_full_disk(&["bogus"], "stderr");
    assert_eq!(output.status.code(), Some(2));
}
