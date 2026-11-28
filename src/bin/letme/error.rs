use std::error::Error;
use std::fmt;
use std::io;

#[derive(Debug)]
pub(crate) enum CliError {
    /// The arguments match no command. Exit code 2, with the usage.
    Usage,
    /// A command matches, but a value is wrong. Exit code 2.
    Invalid(String),
    /// A `letme` call failed. Exit code 1.
    Letme(letme::Error),
    /// The clipboard holds nothing of this MIME type. Exit code 1.
    Empty(String),
    /// Exit code 1.
    Input(io::Error),
    /// Exit code 1.
    Output(io::Error),
    /// The process that keeps the clipboard could not start or be reached. Exit code 1.
    Keeper(io::Error),
    /// That process ended, killed or with no message, before it did the command. Exit code 1.
    KeeperEnded,
    /// That process failed and wrote its own message; exit with its code.
    Reported(u8),
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage => f.write_str("no command matches the arguments"),
            Self::Invalid(message) => f.write_str(message),
            Self::Letme(error) => error.fmt(f),
            Self::Empty(mime) => write!(f, "the clipboard holds no {mime}"),
            Self::Input(_) => f.write_str("cannot read stdin"),
            Self::Output(_) => f.write_str("cannot write stdout"),
            Self::Keeper(_) => f.write_str("cannot start the process that keeps the clipboard"),
            Self::KeeperEnded => {
                f.write_str("the process that keeps the clipboard ended without doing the command")
            }
            Self::Reported(code) => {
                write!(f, "the process that keeps the clipboard exited with {code}")
            }
        }
    }
}

impl Error for CliError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Letme(error) => error.source(),
            Self::Input(error) | Self::Output(error) | Self::Keeper(error) => Some(error),
            Self::Usage
            | Self::Invalid(_)
            | Self::Empty(_)
            | Self::KeeperEnded
            | Self::Reported(_) => None,
        }
    }
}

impl From<letme::Error> for CliError {
    fn from(error: letme::Error) -> Self {
        Self::Letme(error)
    }
}
