use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<example_checksum_pack::Checksum>()
}
