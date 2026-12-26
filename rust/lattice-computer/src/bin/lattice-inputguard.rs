//! Lets go of held input when the control process ends or hangs.

use std::process::ExitCode;

fn main() -> ExitCode {
    match lattice_computer::control::guard::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lattice-inputguard: {error}");
            ExitCode::FAILURE
        }
    }
}
