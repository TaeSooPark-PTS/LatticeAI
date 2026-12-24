use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<repro_notebook_pack::ReproNotebook>()
}
