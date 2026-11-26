use std::fmt;
use std::str::FromStr;

use letme::{Button, Combo, TEXT_MIME, Window};

use crate::error::CliError;

pub(crate) const USAGE: &str = "\
usage: letme <command> [args]

  type <text>                 type text as keystrokes
  paste <text>                put text on the clipboard and paste it
  press <combo>               press a key combination, such as ctrl+shift+t
  control <combo>             the same as press
  move <x> <y>                move the pointer to a screen position
  move --by <dx> <dy>         move the pointer from where it is
  click [left|middle|right|back|forward]
                              click a mouse button (left by default)
  scroll <dx> <dy>            scroll by wheel steps; positive is right and down
  focus --title|--class|--pid <value>
                              activate a window
  copy [--mime <type>]        put stdin on the clipboard (text by default)
  read [--mime <type>]        write the clipboard to stdout (text by default)
";

pub(crate) enum Command {
    Type(String),
    Paste(String),
    Press(Combo),
    MoveTo(i32, i32),
    MoveBy(i32, i32),
    Click(Button),
    Scroll(i32, i32),
    Focus(Window),
    Copy(String),
    Read(String),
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
        ["paste", text] => Command::Paste((*text).to_owned()),
        ["press" | "control", combo] => Command::Press(
            combo
                .parse()
                .map_err(|error: letme::Error| CliError::Invalid(error.to_string()))?,
        ),
        ["move", "--by", dx, dy] => Command::MoveBy(number(dx)?, number(dy)?),
        ["move", x, y] => Command::MoveTo(number(x)?, number(y)?),
        ["click"] => Command::Click(Button::Left),
        ["click", name] => Command::Click(button(name)?),
        ["scroll", dx, dy] => Command::Scroll(number(dx)?, number(dy)?),
        ["focus", "--title", title] => Command::Focus(Window::title(*title)),
        ["focus", "--class", class] => Command::Focus(Window::class(*class)),
        ["focus", "--pid", pid] => Command::Focus(Window::pid(number(pid)?)),
        ["copy"] => Command::Copy(TEXT_MIME.to_owned()),
        ["copy", "--mime", mime] => Command::Copy((*mime).to_owned()),
        ["read"] => Command::Read(TEXT_MIME.to_owned()),
        ["read", "--mime", mime] => Command::Read((*mime).to_owned()),
        _ => return Err(CliError::Usage),
    };
    Ok(command)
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
        assert!(matches!(parse_line("copy"), Ok(Command::Copy(mime)) if mime == TEXT_MIME));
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
        for line in ["bogus", "type", "type a b", "focus kitty"] {
            assert!(matches!(parse_line(line), Err(CliError::Usage)), "{line}");
        }
    }
}
