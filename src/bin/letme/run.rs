use std::io::{self, Read};

use letme::{Capability, Content, LetMe};

use crate::args::{self, Command};
use crate::error::CliError;
use crate::output;

pub(crate) fn run(args: &[String]) -> Result<(), CliError> {
    if matches!(
        args.first().map(String::as_str),
        Some("help" | "-h" | "--help")
    ) {
        return output::stdout(args::USAGE.as_bytes());
    }
    execute(args::parse(args)?)
}

fn execute(command: Command) -> Result<(), CliError> {
    match command {
        Command::Type(text) => LetMe::type_text(&text)?,
        Command::Paste(text) => LetMe::paste(&text)?,
        Command::Press(combo) => LetMe::press(combo)?,
        Command::MoveTo(x, y) => LetMe::move_to(x, y)?,
        Command::MoveBy(dx, dy) => LetMe::move_by(dx, dy)?,
        Command::Click(button) => LetMe::click(button)?,
        Command::Scroll(dx, dy) => LetMe::scroll(dx, dy)?,
        Command::Focus(window) => LetMe::focus(window)?,
        Command::Copy(mime) => copy(mime)?,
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
