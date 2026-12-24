use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<zk_relay_pack::ZkRelay>()
}
