use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<otel_explorer_pack::OtelExplorer>()
}
