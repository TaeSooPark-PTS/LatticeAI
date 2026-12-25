use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<speculative_next_pack::SpeculativeNext>()
}
