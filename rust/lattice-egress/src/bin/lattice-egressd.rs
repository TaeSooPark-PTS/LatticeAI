//! Opens connections for the host. See [`lattice_egress::egressd`].

fn main() -> std::process::ExitCode {
    lattice_egress::egressd::run()
}
