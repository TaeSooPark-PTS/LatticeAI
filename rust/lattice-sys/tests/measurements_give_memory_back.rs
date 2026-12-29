#![cfg(target_os = "macos")]

use std::io::Write;
use std::time::Duration;

const MIB: u64 = 1024 * 1024;

fn footprint() -> u64 {
    lattice_sys::process_footprint(std::process::id())
        .expect("footprint")
        .physical_bytes
}

#[test]
fn hardware_measurements_do_not_keep_their_buffers() {
    let mut file = tempfile::NamedTempFile::new().expect("file");
    for _ in 0..32 {
        file.write_all(&vec![7u8; 1 << 20]).expect("write");
    }
    let before = footprint();
    let triad = lattice_sys::measure_cpu_triad(64 << 20, Duration::from_millis(50), 4);
    assert!(triad.gbps > 0.0);
    lattice_sys::measure_uncached_read(file.path(), &lattice_sys::ReadPlan::default())
        .expect("read");
    let kept = footprint().saturating_sub(before) / MIB;
    assert!(kept < 6, "the measurements kept {kept} MiB");
}
