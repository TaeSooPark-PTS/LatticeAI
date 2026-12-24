use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<podcast_mix_pack::PodcastMix>()
}
