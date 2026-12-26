use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use super::engines::InstalledEngines;
use super::server::{serve, Limits};

const USAGE: &str = "usage: lattice-inferd --models <folder>
Speaks the speech protocol over its standard input and output. The host starts it.";

/// Runs the process with the arguments that follow its name.
pub fn run(arguments: impl IntoIterator<Item = std::ffi::OsString>) -> ExitCode {
    let mut arguments = arguments.into_iter();
    let folder = match (arguments.next(), arguments.next(), arguments.next()) {
        (Some(flag), Some(folder), None) if flag == "--models" => PathBuf::from(folder),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let engines = Arc::new(InstalledEngines::new(folder));
    match serve(
        std::io::stdin(),
        std::io::stdout(),
        engines,
        Limits::default(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lattice-inferd: {error}");
            ExitCode::FAILURE
        }
    }
}
