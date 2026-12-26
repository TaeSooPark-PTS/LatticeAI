//! Opens connections for the host. See [`lattice_egress::egressd`].

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(code) = lattice_sys::held::run() {
        return code;
    }
    lattice_egress::egressd::run()
}
