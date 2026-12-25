use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<webxr_spatial_pack::WebxrSpatial>()
}
