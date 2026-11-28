use std::env;
use std::io::{self, Read};

use letme::{Capability, Content, LetMe};

use crate::args::{self, Command};
use crate::error::CliError;
use crate::{keeper, output};

/// `LETME_BACKEND=none` fails each command as a desktop that offers nothing would, without
/// connecting, so tests can run `letme` on a desktop without typing into it.
const BACKEND_VARIABLE: &str = "LETME_BACKEND";

pub(crate) fn run(args: &[String]) -> Result<(), CliError> {
    match args.split_first() {
        Some((first, _)) if matches!(first.as_str(), "help" | "-h" | "--help") => {
            return output::stdout(args::USAGE.as_bytes());
        }
        Some((first, _)) if matches!(first.as_str(), "--version" | "-V") => {
            return output::stdout(concat!("letme ", env!("CARGO_PKG_VERSION"), "\n").as_bytes());
        }
        Some((first, rest)) if first == keeper::FLAG => return keeper::serve(rest),
        _ => {}
    }
    let command = args::parse(args)?;
    if env::var_os(BACKEND_VARIABLE).is_some_and(|name| name == "none") {
        return Err(letme::Error::Unsupported(command.capability()).into());
    }
    if command.sets_clipboard() {
        return keeper::hand_off(args, &command);
    }
    execute(command)
}

pub(crate) fn execute(command: Command) -> Result<(), CliError> {
    match command {
        Command::Type(text) => LetMe::type_text(&text)?,
        Command::Paste { text, keys: None } => LetMe::paste(&text)?,
        Command::Paste {
            text,
            keys: Some(keys),
        } => LetMe::paste_with(&text, keys)?,
        Command::Insert(text) => LetMe::insert(&text)?,
        Command::Press(combo) => LetMe::press(combo)?,
        Command::MoveTo(x, y) => LetMe::move_to(x, y)?,
        Command::MoveBy(dx, dy) => LetMe::move_by(dx, dy)?,
        Command::Click(button) => LetMe::click(button)?,
        Command::Scroll(dx, dy) => LetMe::scroll(dx, dy)?,
        Command::Focus(window) => LetMe::focus(window)?,
        Command::Copy { mime, foreground } => {
            copy(mime)?;
            if foreground {
                LetMe::keep_clipboard()?;
            }
        }
        Command::Read(mime) => read(&mime)?,
    }
    Ok(())
}

fn copy(mime: String) -> Result<(), CliError> {
    if !LetMe::can(Capability::Clipboard)? {
        return Err(letme::Error::Unsupported(Capability::Clipboard).into());
    }
    let mut data = Vec::new();
    io::stdin()
        .read_to_end(&mut data)
        .map_err(CliError::Input)?;
    LetMe::copy(Content::new(mime, data))?;
    Ok(())
}

fn read(mime: &str) -> Result<(), CliError> {
    let data = LetMe::read(mime)?.ok_or_else(|| CliError::Empty(mime.to_owned()))?;
    output::stdout(&data)
}
