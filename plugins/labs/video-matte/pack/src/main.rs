use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<video_matte_pack::VideoMatte>()
}
