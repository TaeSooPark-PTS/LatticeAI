use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<audio_text_edit_pack::AudioTextEdit>()
}
