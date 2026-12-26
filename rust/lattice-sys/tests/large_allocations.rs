#![cfg(all(target_os = "linux", target_env = "gnu"))]

use std::hint::black_box;
use std::sync::mpsc::channel;
use std::thread;

const MIB: usize = 1024 * 1024;
const THREADS: usize = 16;

fn own_memory_mib() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status
        .lines()
        .find(|line| line.starts_with("RssAnon:"))
        .unwrap();
    line.split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<usize>()
        .unwrap()
        / 1024
}

fn use_and_free(mib: usize) {
    black_box(vec![1u8; mib * MIB]);
}

#[test]
fn threads_that_stay_alive_do_not_keep_the_large_buffers_they_freed() {
    assert!(lattice_sys::return_large_allocations());
    use_and_free(20);
    let before = own_memory_mib();
    let mut waiting = Vec::new();
    for _ in 0..THREADS {
        let (finished, wait_for_work) = channel();
        let (release, wait_for_release) = channel::<()>();
        let worker = thread::spawn(move || {
            let _small = black_box(vec![1u8; 64]);
            use_and_free(19);
            finished.send(()).unwrap();
            let _ = wait_for_release.recv();
        });
        wait_for_work.recv().unwrap();
        waiting.push((release, worker));
    }
    let kept = own_memory_mib().saturating_sub(before);
    for (release, worker) in waiting {
        drop(release);
        worker.join().unwrap();
    }
    assert!(
        kept < 19,
        "{THREADS} idle threads kept {kept} MiB of buffers they had freed"
    );
}
