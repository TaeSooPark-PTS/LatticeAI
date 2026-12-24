use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<cloud_live_pack::CloudLive>()
}
