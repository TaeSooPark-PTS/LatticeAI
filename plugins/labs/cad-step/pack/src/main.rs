use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<cad_step_pack::CadStep>()
}
