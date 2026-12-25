use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<music_omr_pack::MusicOmr>()
}
