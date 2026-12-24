use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<voice_restore_pack::VoiceRestore>()
}
