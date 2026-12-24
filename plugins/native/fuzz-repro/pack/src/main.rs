use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<fuzz_repro_pack::FuzzRepro>()
}
