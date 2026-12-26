use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<dap_debugger_pack::Debugger>()
}
