use std::fmt;
use std::str::FromStr;

use letme::{Button, Capability, Combo, TEXT_MIME, Window};

use crate::error::CliError;

pub(crate) const USAGE: &str = "\
usage: letme <command> [args]

  type <text>                 type text as keystrokes
  paste [--keys <combo>] <text>
                              put text on the clipboard and paste it
  insert <text>               type short text, paste the rest and restore the clipboard
  press <combo>               press a key combination, such as ctrl+shift+t
  control <combo>             the same as press
  move <x> <y>                move the pointer to a screen position
  move --by <dx> <dy>         move the pointer from where it is
  click [left|middle|right|back|forward]
                              click a mouse button (left by default)
  scroll <dx> <dy>            scroll by wheel steps; positive is right and down
  focus --title|--class|--pid <value>
                              activate a window
  copy [--mime <type>] [--foreground]
                              put stdin on the clipboard (text by default)
  read [--mime <type>]        write the clipboard to stdout (text by default)
  --version                   print the version
";

pub(crate) enum Command {
    Type(String),
    Paste { text: String, keys: Option<Combo> },
    Insert(String),
    Press(Combo),
    MoveTo(i32, i32),
    MoveBy(i32, i32),
    Click(Button),
    Scroll(i32, i32),
    Focus(Window),
    Copy { mime: String, foreground: bool },
    Read(String),
}

impl Command {
    /// The capability whose absence the command reports first.
    pub(crate) fn capability(&self) -> Capability {
        match self {
            Self::Type(_) | Self::Insert(_) | Self::Press(_) => Capability::Keyboard,
            Self::Paste { .. } | Self::Copy { .. } | Self::Read(_) => Capability::Clipboard,
            Self::MoveTo(..) | Self::MoveBy(..) | Self::Click(_) | Self::Scroll(..) => {
                Capability::Pointer
            }
            Self::Focus(_) => Capability::Focus,
        }
    }

    /// Whether the command leaves the clipboard to this process: on X11 and Wayland the clipboard
    /// lasts only while the process that set it runs.
    pub(crate) fn sets_clipboard(&self) -> bool {
        matches!(
            self,
            Self::Paste { .. }
                | Self::Insert(_)
                | Self::Copy {
                    foreground: false,
                    ..
                }
        )
    }
}

pub(crate) fn read() -> Result<Vec<String>, CliError> {
    std::env::args_os()
        .skip(1)
        .map(|arg| {
            arg.into_string()
                .map_err(|arg| CliError::Invalid(format!("not UTF-8: {arg:?}")))
        })
        .collect()
}

pub(crate) fn parse(args: &[String]) -> Result<Command, CliError> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let command = match args.as_slice() {
        ["type", text] => Command::Type((*text).to_owned()),
        ["paste", text] => Command::Paste {
            text: (*text).to_owned(),
            keys: None,
        },
        ["paste", "--keys", keys, text] => Command::Paste {
            text: (*text).to_owned(),
            keys: Some(combo(keys)?),
        },
        ["insert", text] => Command::Insert((*text).to_owned()),
        ["press" | "control", keys] => Command::Press(combo(keys)?),
        ["move", "--by", dx, dy] => Command::MoveBy(number(dx)?, number(dy)?),
        ["move", x, y] => Command::MoveTo(number(x)?, number(y)?),
        ["click"] => Command::Click(Button::Left),
        ["click", name] => Command::Click(button(name)?),
        ["scroll", dx, dy] => Command::Scroll(number(dx)?, number(dy)?),
        ["focus", "--title", title] => Command::Focus(Window::title(*title)),
        ["focus", "--class", class] => Command::Focus(Window::class(*class)),
        ["focus", "--pid", pid] => Command::Focus(Window::pid(number(pid)?)),
        ["copy", options @ ..] => copy(options)?,
        ["read"] => Command::Read(TEXT_MIME.to_owned()),
        ["read", "--mime", mime] => Command::Read((*mime).to_owned()),
        _ => return Err(CliError::Usage),
    };
    Ok(command)
}

/// `--mime <type>` and `--foreground`, in either order.
fn copy(mut options: &[&str]) -> Result<Command, CliError> {
    let mut mime = None;
    let mut foreground = false;
    loop {
        match options {
            [] => break,
            ["--mime", value, rest @ ..] if mime.is_none() => {
                mime = Some((*value).to_owned());
                options = rest;
            }
            ["--foreground", rest @ ..] if !foreground => {
                foreground = true;
                options = rest;
            }
            _ => return Err(CliError::Usage),
        }
    }
    Ok(Command::Copy {
        mime: mime.unwrap_or_else(|| TEXT_MIME.to_owned()),
        foreground,
    })
}

fn combo(text: &str) -> Result<Combo, CliError> {
    text.parse()
        .map_err(|error: letme::Error| CliError::Invalid(error.to_string()))
}

fn number<T>(text: &str) -> Result<T, CliError>
where
    T: FromStr,
    T::Err: fmt::Display,
{
    text.parse()
        .map_err(|error| CliError::Invalid(format!("not a valid number: {text:?} ({error})")))
}

fn button(name: &str) -> Result<Button, CliError> {
    match name {
        "left" => Ok(Button::Left),
        "middle" => Ok(Button::Middle),
        "right" => Ok(Button::Right),
        "back" => Ok(Button::Back),
        "forward" => Ok(Button::Forward),
        _ => Err(CliError::Invalid(format!("not a mouse button: {name:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_line(line: &str) -> Result<Command, CliError> {
        let args: Vec<String> = line.split(' ').map(str::to_owned).collect();
        parse(&args)
    }

    #[test]
    fn well_formed_commands_parse() {
        assert!(matches!(
            parse_line("move 1 -2"),
            Ok(Command::MoveTo(1, -2))
        ));
        assert!(matches!(
            parse_line("click"),
            Ok(Command::Click(Button::Left))
        ));
    }

    #[test]
    fn copy_and_paste_take_their_options() {
        assert!(matches!(
            parse_line("copy"),
            Ok(Command::Copy { mime, foreground: false }) if mime == TEXT_MIME
        ));
        assert!(matches!(
            parse_line("copy --foreground --mime image/png"),
            Ok(Command::Copy { mime, foreground: true }) if mime == "image/png"
        ));
        let ctrl_shift_v = Combo::new(
            [letme::Modifier::Control, letme::Modifier::Shift],
            letme::Key::Char('v'),
        )
        .unwrap();
        assert!(matches!(
            parse_line("paste --keys ctrl+shift+v hi"),
            Ok(Command::Paste { text, keys: Some(keys) }) if text == "hi" && keys == ctrl_shift_v
        ));
    }

    #[test]
    fn only_commands_that_leave_the_clipboard_to_letme_set_it() {
        for line in ["paste hi", "insert hi", "copy", "copy --mime image/png"] {
            assert!(parse_line(line).unwrap().sets_clipboard(), "{line}");
        }
        for line in ["copy --foreground", "type hi", "read"] {
            assert!(!parse_line(line).unwrap().sets_clipboard(), "{line}");
        }
    }

    #[test]
    fn control_is_press() {
        for line in ["press ctrl+t", "control ctrl+t"] {
            let expected = Combo::new([letme::Modifier::Control], letme::Key::Char('t')).unwrap();
            assert!(
                matches!(parse_line(line), Ok(Command::Press(combo)) if combo == expected),
                "{line}"
            );
        }
    }

    #[test]
    fn wrong_values_are_invalid_and_wrong_shapes_are_usage() {
        for line in ["move 1.5 2", "press ctrl+", "click wheel", "focus --pid x"] {
            assert!(
                matches!(parse_line(line), Err(CliError::Invalid(_))),
                "{line}"
            );
        }
        for line in [
            "bogus",
            "type",
            "type a b",
            "focus kitty",
            "copy --mime",
            "copy --foreground --foreground",
            "paste --keys ctrl+v",
        ] {
            assert!(matches!(parse_line(line), Err(CliError::Usage)), "{line}");
        }
    }
}
