//! The speech process.

use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_inferd::daemon::run(std::env::args_os().skip(1))
}
