#![forbid(unsafe_code)]

mod args;
mod error;
mod keeper;
mod output;
mod run;

use std::error::Error;
use std::process::ExitCode;

use error::CliError;

fn main() -> ExitCode {
    match args::read().and_then(|args| run::run(&args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report(&error),
    }
}

fn report(error: &CliError) -> ExitCode {
    match error {
        CliError::Usage => {
            output::stderr(args::USAGE);
            ExitCode::from(2)
        }
        CliError::Invalid(_) => {
            output::stderr(&format!("letme: {}\n", describe(error)));
            ExitCode::from(2)
        }
        CliError::Letme(_)
        | CliError::Empty(_)
        | CliError::Input(_)
        | CliError::Output(_)
        | CliError::Keeper(_)
        | CliError::KeeperEnded => {
            output::stderr(&format!("letme: {}\n", describe(error)));
            ExitCode::FAILURE
        }
        CliError::Reported(code) => ExitCode::from(*code),
    }
}

fn describe(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(source) = cause {
        text.push_str(": ");
        text.push_str(&source.to_string());
        cause = source.source();
    }
    text
}
