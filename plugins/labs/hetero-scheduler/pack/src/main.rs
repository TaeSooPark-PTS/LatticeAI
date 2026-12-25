use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<hetero_scheduler_pack::HeteroScheduler>()
}
