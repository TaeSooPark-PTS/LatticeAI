use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<audio_diarization_pack::AudioDiarization>()
}
