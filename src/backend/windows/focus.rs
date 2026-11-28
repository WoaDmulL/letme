use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use letme_sys::WindowId;

use super::{reachable, refused};
use crate::api::{WindowMatch, same_class};
use crate::backend::{Focus, timing};
use crate::{Error, Result, Window};

/// The top-level windows a user can switch to: visible, titled, and neither cloaked nor tool
/// windows. A class is the name of the program that made the window, without `.exe`; case does
/// not matter. Of several matches, the frontmost wins. `wait` is how long Windows may take to
/// bring the window to the foreground.
pub(crate) struct WindowsFocus {
    pub(crate) wait: Duration,
}

impl Focus for WindowsFocus {
    fn focus(&mut self, window: Window) -> Result<()> {
        let Some(target) = find(&window.0)? else {
            return Err(Error::NoWindow(window));
        };
        if letme_sys::foreground_window() != Some(target) {
            reachable(None)?;
            target.activate().map_err(refused)?;
        }
        if wait_until_foreground(target, self.wait) {
            Ok(())
        } else {
            Err(Error::NotActivated(window))
        }
    }
}

/// A window as [`matches`] sees it.
struct Candidate<'a> {
    title: &'a str,
    pid: Option<u32>,
    image: Option<&'a Path>,
}

fn find(wanted: &WindowMatch) -> Result<Option<WindowId>> {
    let mut images = HashMap::new();
    for window in letme_sys::top_level_windows().map_err(refused)? {
        if !window.is_visible() || window.is_cloaked() || window.is_tool_window() {
            continue;
        }
        let title = window.title();
        if title.is_empty() {
            continue;
        }
        let pid = window.process();
        let image = if let (WindowMatch::Class(_), Some(pid)) = (wanted, pid) {
            let image = images.entry(pid);
            image
                .or_insert_with(|| letme_sys::process_image(pid).ok())
                .as_deref()
        } else {
            None
        };
        let candidate = Candidate {
            title: &title,
            pid,
            image,
        };
        if matches(&candidate, wanted) {
            return Ok(Some(window));
        }
    }
    Ok(None)
}

fn matches(window: &Candidate<'_>, wanted: &WindowMatch) -> bool {
    match wanted {
        WindowMatch::Title(text) => window.title.contains(text.as_str()),
        WindowMatch::Class(class) => window.image.is_some_and(|image| is_program(image, class)),
        WindowMatch::Pid(pid) => window.pid == Some(*pid),
    }
}

/// Whether `image` is the program `name`: its file name, or the name without the extension.
fn is_program(image: &Path, name: &str) -> bool {
    let same =
        |part: Option<&OsStr>| part.is_some_and(|part| same_class(name, &part.to_string_lossy()));
    same(image.file_stem()) || same(image.file_name())
}

/// Waiting here means a `type` right after `focus` reaches the new window.
fn wait_until_foreground(target: WindowId, wait: Duration) -> bool {
    let deadline = timing::deadline(wait);
    loop {
        if letme_sys::foreground_window() == Some(target) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(timing::FOCUS_POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notepad(title: &str) -> Candidate<'_> {
        Candidate {
            title,
            pid: Some(4242),
            image: Some(Path::new(r"C:\Windows\System32\notepad.exe")),
        }
    }

    #[test]
    fn a_title_matches_by_any_part_of_it() {
        let window = notepad("notes.txt - Notepad");
        assert!(matches(&window, &WindowMatch::Title("notes".to_owned())));
        assert!(!matches(&window, &WindowMatch::Title("notepad".to_owned())));
    }

    #[test]
    fn a_class_is_the_program_name_with_or_without_exe_in_any_case() {
        let window = notepad("Untitled - Notepad");
        for class in ["notepad", "Notepad", "notepad.exe", "NOTEPAD.EXE"] {
            assert!(
                matches(&window, &WindowMatch::Class(class.to_owned())),
                "{class}"
            );
        }
        for class in ["note", "System32", "Notepad.com"] {
            assert!(
                !matches(&window, &WindowMatch::Class(class.to_owned())),
                "{class}"
            );
        }
    }

    #[test]
    fn a_window_whose_program_is_unknown_matches_no_class() {
        let window = Candidate {
            image: None,
            ..notepad("Untitled - Notepad")
        };
        assert!(!matches(&window, &WindowMatch::Class("notepad".to_owned())));
    }

    #[test]
    fn a_pid_matches_the_process_that_made_the_window() {
        let window = notepad("Untitled - Notepad");
        assert!(matches(&window, &WindowMatch::Pid(4242)));
        assert!(!matches(&window, &WindowMatch::Pid(1)));
    }
}
