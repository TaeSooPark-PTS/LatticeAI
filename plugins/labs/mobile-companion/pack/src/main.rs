use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<mobile_companion_pack::MobileCompanion>()
}
