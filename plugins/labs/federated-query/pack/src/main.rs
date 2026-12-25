use std::process::ExitCode;

fn main() -> ExitCode {
    lattice_pack_sdk::native::main::<federated_query_pack::FederatedQuery>()
}
