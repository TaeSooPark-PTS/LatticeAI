use std::time::Duration;

fn main() {
    let mut profile = lattice_sys::detect();
    if std::env::args().any(|arg| arg == "--bandwidth") {
        let triad = lattice_sys::measure_cpu_triad(
            64 << 20,
            Duration::from_millis(500),
            profile.cpu.performance_cores.max(1),
        );
        profile.bandwidth.cpu_triad_gbps = Some(triad.gbps);
    }
    match serde_json::to_string_pretty(&profile) {
        Ok(text) => println!("{text}"),
        Err(err) => {
            eprintln!("hardware_profile: {err}");
            std::process::exit(1);
        }
    }
}
