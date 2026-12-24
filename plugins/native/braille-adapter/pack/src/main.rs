use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<braille_adapter_pack::BrailleAdapter>()
}
