use std::process::ExitCode;
use std::time::Duration;

/// Time in which the last answer leaves.
const LAST_ANSWER: Duration = Duration::from_secs(1);

fn main() -> ExitCode {
    std::thread::spawn(|| loop {
        std::thread::sleep(LAST_ANSWER);
        if smt_z3_pack::solve::spent() {
            std::thread::sleep(LAST_ANSWER);
            std::process::exit(1);
        }
    });
    lattice_pack_sdk::native::main::<smt_z3_pack::SmtZ3>()
}
