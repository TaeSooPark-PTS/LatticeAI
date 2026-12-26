use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<blender_live_pack::BlenderLive>()
}
