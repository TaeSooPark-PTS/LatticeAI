use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<layer_sharding_pack::LayerSharding>()
}
