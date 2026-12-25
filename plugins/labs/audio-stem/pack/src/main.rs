use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<audio_stem_pack::AudioStem>()
}
