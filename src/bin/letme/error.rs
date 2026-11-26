use std::error::Error;
use std::fmt;
use std::io;

#[derive(Debug)]
pub(crate) enum CliError {
    /// The arguments match no command. Exit code 2, with the usage.
    Usage,
    /// A command matches, but a value is wrong. Exit code 2.
    Invalid(String),
    /// The desktop refused. Exit code 1.
    Letme(letme::Error),
    /// The clipboard holds nothing of this MIME type. Exit code 1.
    Empty(String),
    /// Exit code 1.
    Input(io::Error),
    /// Exit code 1.
    Output(io::Error),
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
        }
    }
}

impl Error for CliError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Letme(error) => error.source(),
            Self::Input(error) | Self::Output(error) => Some(error),
            Self::Usage | Self::Invalid(_) | Self::Empty(_) => None,
        }
    }
}

impl From<letme::Error> for CliError {
    fn from(error: letme::Error) -> Self {
        Self::Letme(error)
    }
}
