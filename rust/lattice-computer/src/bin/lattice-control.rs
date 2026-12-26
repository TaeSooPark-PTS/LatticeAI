//! Performs desktop actions for the application, without any network.

use std::process::ExitCode;

fn main() -> ExitCode {
    match lattice_computer::control::program::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lattice-control: {error}");
            ExitCode::FAILURE
        }
    }
}
