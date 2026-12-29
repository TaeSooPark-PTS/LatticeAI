use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::scratch::Scratch;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TriadMeasurement {
    pub gbps: f32,
    pub threads: u16,
    pub array_bytes: u64,
    pub passes: u32,
    pub elapsed_ms: u64,
}

pub fn measure_cpu_triad(array_bytes: usize, budget: Duration, threads: u16) -> TriadMeasurement {
    let elements = (array_bytes / std::mem::size_of::<f64>()).max(1024);
    let Some(moved) = elements.checked_mul(3 * std::mem::size_of::<f64>()) else {
        return TriadMeasurement {
            gbps: 0.0,
            threads: threads.max(1),
            array_bytes: 0,
            passes: 0,
            elapsed_ms: 0,
        };
    };
    let threads = usize::from(threads.max(1));
    let mut a = Scratch::filled(elements, 0.0f64);
    let b = Scratch::filled(elements, 1.0f64);
    let c = Scratch::filled(elements, 2.0f64);
    let chunk = elements.div_ceil(threads);
    let started = Instant::now();
    let mut best = f64::INFINITY;
    let mut passes = 0u32;
    while passes < 2 || (started.elapsed() < budget && passes < 64) {
        let pass_started = Instant::now();
        std::thread::scope(|scope| {
            for ((a_part, b_part), c_part) in a
                .chunks_mut(chunk)
                .zip(b.chunks(chunk))
                .zip(c.chunks(chunk))
            {
                scope.spawn(move || triad(a_part, b_part, c_part, 3.0));
            }
        });
        best = best.min(pass_started.elapsed().as_secs_f64());
        passes += 1;
    }
    let moved = moved as f64;
    let gbps = if best.is_finite() && best > 0.0 {
        (moved / best / 1e9) as f32
    } else {
        0.0
    };
    std::hint::black_box(&a[..]);
    TriadMeasurement {
        gbps,
        threads: u16::try_from(threads).unwrap_or(u16::MAX),
        array_bytes: (elements * std::mem::size_of::<f64>()) as u64,
        passes,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}

fn triad(a: &mut [f64], b: &[f64], c: &[f64], scalar: f64) {
    for ((out, left), right) in a.iter_mut().zip(b).zip(c) {
        *out = left + scalar * right;
    }
}

#[test]
fn rejects_unrepresentable_triad_before_allocating() {
    let result = measure_cpu_triad(usize::MAX, Duration::ZERO, 1);
    assert_eq!((result.passes, result.array_bytes), (0, 0));
}
