use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<homelab_interlock_pack::HomelabInterlock>()
}
