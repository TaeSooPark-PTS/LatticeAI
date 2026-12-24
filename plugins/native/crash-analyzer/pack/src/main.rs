use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<crash_analyzer_pack::CrashAnalyzer>()
}
