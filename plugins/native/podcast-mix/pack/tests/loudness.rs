//! Test signals of EBU Tech 3341 and EBU Tech 3342.

use std::f64::consts::PI;

use podcast_mix_pack::limiter::Limiter;
use podcast_mix_pack::loudness::{from_db, Loudness, Meter, RATE};

/// Stereo sine of 1 kHz with these levels in dBFS for these seconds.
fn tone(parts: &[(f64, f64)]) -> Loudness {
    let mut meter = Meter::new(2);
    let mut at = 0_u64;
    for (level, seconds) in parts {
        let samples: Vec<f32> = (0..(seconds * f64::from(RATE)) as u64)
            .flat_map(|n| {
                let angle = 2.0 * PI * 1_000.0 * (at + n) as f64 / f64::from(RATE);
                [(angle.sin() * from_db(*level)) as f32; 2]
            })
            .collect();
        at += samples.len() as u64 / 2;
        meter.push(&samples);
    }
    meter.finish()
}

#[test]
fn integrated_loudness_follows_ebu_3341() {
    let cases: [(&[(f64, f64)], f64); 5] = [
        (&[(-23.0, 20.0)], -23.0),
        (&[(-33.0, 20.0)], -33.0),
        (&[(-36.0, 10.0), (-23.0, 60.0), (-36.0, 10.0)], -23.0),
        (
            &[
                (-72.0, 10.0),
                (-36.0, 10.0),
                (-23.0, 60.0),
                (-36.0, 10.0),
                (-72.0, 10.0),
            ],
            -23.0,
        ),
        (&[(-26.0, 20.0), (-20.0, 20.1), (-26.0, 20.0)], -23.0),
    ];
    for (parts, expected) in cases {
        let measured = tone(parts).integrated.unwrap_or(0.0);
        eprintln!("expected {expected}, measured {measured:.3}");
        assert!((measured - expected).abs() <= 0.1);
    }
    assert_eq!(tone(&[(-80.0, 5.0)]).integrated, None);
}

#[test]
fn loudness_range_follows_ebu_3342() {
    let cases: [(&[(f64, f64)], f64); 4] = [
        (&[(-20.0, 20.0), (-30.0, 20.0)], 10.0),
        (&[(-20.0, 20.0), (-15.0, 20.0)], 5.0),
        (&[(-40.0, 20.0), (-20.0, 20.0)], 20.0),
        (
            &[
                (-50.0, 20.0),
                (-35.0, 20.0),
                (-20.0, 20.0),
                (-35.0, 20.0),
                (-50.0, 20.0),
            ],
            15.0,
        ),
    ];
    for (parts, expected) in cases {
        let measured = tone(parts).range;
        eprintln!("expected {expected}, measured {measured:.3}");
        assert!((measured - expected).abs() <= 1.0);
    }
}

#[test]
fn true_peak_sees_between_the_samples() {
    for (divisor, phase) in [(4.0, 0.0), (4.0, 45.0), (6.0, 60.0), (8.0, 67.5)] {
        let samples: Vec<f32> = (0..RATE)
            .flat_map(|n| {
                let fade = (f64::from(n.min(RATE - n)) / 2_400.0).min(1.0);
                let angle = 2.0 * PI * f64::from(n) / divisor + f64::to_radians(phase);
                [(angle.sin() * 0.5 * fade) as f32; 2]
            })
            .collect();
        let mut meter = Meter::new(2);
        meter.push(&samples);
        let peak = meter.finish().true_peak;
        eprintln!("rate/{divisor} at {phase} degrees: {peak:.3} dBTP");
        assert!((-6.42..=-5.82).contains(&peak));
    }
}

#[test]
fn the_limiter_keeps_length_and_place_and_stops_every_peak() {
    let mut state = 88_172_645_463_325_252_u64;
    let samples: Vec<f32> = (0..RATE as usize * 4)
        .map(|n| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = (state >> 40) as f32 / (1 << 23) as f32 - 1.0;
            let burst = if (n / 5_000) % 3 == 0 { 1.0 } else { 0.05 };
            noise * burst
        })
        .collect();
    for gain in [1.0, 3.0, 10.0] {
        let mut limiter = Limiter::new(gain, 0.5);
        let mut out = Vec::new();
        for part in samples.chunks(9_998) {
            limiter.push(part, &mut out);
        }
        limiter.finish(&mut out);
        assert_eq!(out.len(), samples.len());
        let mut meter = Meter::new(2);
        meter.push(&out);
        let peak = meter.finish().true_peak;
        eprintln!("gain {gain}: {peak:.3} dBTP for a ceiling of -6.021");
        assert!(peak < -6.021 + 0.15);
        for (new, old) in out.iter().zip(&samples) {
            assert!(new * old >= 0.0 && new.abs() <= old.abs() * gain as f32 * 1.0001);
        }
    }
    let quiet: Vec<f32> = samples.iter().map(|sample| sample * 0.1).collect();
    let mut limiter = Limiter::new(1.0, 0.5);
    let mut out = Vec::new();
    limiter.push(&quiet, &mut out);
    limiter.finish(&mut out);
    let worst = out
        .iter()
        .zip(&quiet)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max);
    assert!(worst < 1e-6, "{worst}");
}
