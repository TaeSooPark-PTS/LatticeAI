//! Finds one recording inside another with GCC-PHAT.
//!
//! Short probes of the shorter recording are searched in the whole longer one. Cross-correlation
//! with phase transform looks only at timing, so microphones, rooms and levels may differ. Probes
//! that agree on a place outvote the others, and their small differences tell how the clocks drift.

use std::sync::Arc;

use audio_text_edit::pcm::Pcm;
use audio_text_edit::work::checkpoint;
use lattice_pack_sdk::{Host, PackResult};
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

/// Sample rate of the search.
pub const RATE: u32 = 8_000;

/// Samples in one probe: 8.2 seconds.
const PROBE: usize = 1 << 16;
const SIZE: usize = 2 * PROBE;
const LOW_HZ: usize = 120;
const HIGH_HZ: usize = 3_500;
const FEW_PROBES: u64 = 6;
const MANY_PROBES: u64 = 48;
const CANDIDATES: usize = 4;
/// Peaks are measured in standard deviations. Voices that have nothing in common reach about 12
/// once, and 9.5 where two probes agree by chance.
const PROBE_LIMIT: f32 = 7.5;
const CHANCE: f32 = 8.0;
/// How far the probes that agree must be above chance, all together.
const EVIDENCE: f32 = 8.0;
const MAX_DRIFT: f64 = 3e-4;
const JITTER_SECONDS: f64 = 0.012;

/// Time in one recording as a line over the time in another: `offset + rate * seconds`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub offset: f64,
    pub rate: f64,
}

impl Line {
    pub const SAME: Self = Self {
        offset: 0.0,
        rate: 1.0,
    };

    pub fn at(self, seconds: f64) -> f64 {
        self.offset + self.rate * seconds
    }

    pub fn inverse(self) -> Self {
        Self {
            offset: -self.offset / self.rate,
            rate: 1.0 / self.rate,
        }
    }

    /// First this line, then `next`.
    pub fn then(self, next: Self) -> Self {
        Self {
            offset: next.at(self.offset),
            rate: next.rate * self.rate,
        }
    }
}

/// Where a recording lies in another one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    /// Time in the reference over time in the recording.
    pub line: Line,
    /// Mean peak of the probes that agree, in standard deviations.
    pub strength: f64,
    pub probes: usize,
    /// Whether another place fits nearly as well.
    pub ambiguous: bool,
}

#[derive(Debug, Clone, Copy)]
struct Hit {
    probe: usize,
    /// Middle of the probe, in seconds.
    time: f64,
    offset: f64,
    peak: f32,
}

struct Probe {
    start: i64,
    spectrum: Vec<Complex32>,
    best: Vec<(i64, f32)>,
    fraction: Vec<f32>,
}

/// Finds `recording` in `reference`. Both have [`RATE`] and one channel.
pub fn locate(
    host: &dyn Host,
    reference: &mut Pcm,
    recording: &mut Pcm,
) -> PackResult<Option<Match>> {
    if recording.frames > reference.frames {
        let found = locate(host, recording, reference)?;
        return Ok(found.map(|found| Match {
            line: found.line.inverse(),
            ..found
        }));
    }
    for count in [FEW_PROBES, MANY_PROBES] {
        let found = search(host, reference, recording, count)?;
        if found.is_some() {
            return Ok(found);
        }
        if recording.frames <= PROBE as u64 * FEW_PROBES {
            break;
        }
    }
    Ok(None)
}

fn search(
    host: &dyn Host,
    reference: &mut Pcm,
    recording: &mut Pcm,
    count: u64,
) -> PackResult<Option<Match>> {
    let mut planner = FftPlanner::new();
    let forward = planner.plan_fft_forward(SIZE);
    let backward = planner.plan_fft_inverse(SIZE);
    let mut probes = Vec::new();
    for start in probe_places(recording, count)? {
        let mut spectrum = spectrum(&forward, recording, start, PROBE)?;
        spectrum.iter_mut().for_each(|value| *value = value.conj());
        probes.push(Probe {
            start,
            spectrum,
            best: Vec::new(),
            fraction: Vec::new(),
        });
    }
    let scale = 1.0 / (2.0 * band().len() as f32).sqrt();
    let mut product = vec![Complex32::default(); SIZE];
    let mut scratch = vec![Complex32::default(); backward.get_inplace_scratch_len()];
    let mut chunk = -(PROBE as i64);
    while chunk < reference.frames as i64 {
        checkpoint(host)?;
        let here = spectrum(&forward, reference, chunk, SIZE)?;
        for probe in &mut probes {
            for ((product, a), b) in product.iter_mut().zip(&here).zip(&probe.spectrum) {
                *product = a * b;
            }
            backward.process_with_scratch(&mut product, &mut scratch);
            probe.keep_best(&product, chunk, scale);
        }
        chunk += PROBE as i64;
    }
    let hits: Vec<Hit> = probes
        .iter()
        .enumerate()
        .flat_map(|(number, probe)| {
            probe
                .best
                .iter()
                .zip(&probe.fraction)
                .map(move |(&(place, peak), part)| {
                    let time = |frame: f64| frame / f64::from(RATE);
                    Hit {
                        probe: number,
                        time: time(probe.start as f64 + PROBE as f64 / 2.0),
                        offset: time((place - probe.start) as f64 + f64::from(*part)),
                        peak,
                    }
                })
        })
        .filter(|hit| hit.peak >= PROBE_LIMIT)
        .collect();
    Ok(vote(&hits))
}

impl Probe {
    /// Remembers the highest peaks, not two of them next to each other.
    fn keep_best(&mut self, correlation: &[Complex32], chunk: i64, scale: f32) {
        let at = |lag: usize| correlation[lag % SIZE].re * scale;
        for lag in 0..PROBE {
            let peak = at(lag);
            let lowest = if self.best.len() < CANDIDATES {
                PROBE_LIMIT - 1.0
            } else {
                self.best[CANDIDATES - 1].1
            };
            let before = at((lag + SIZE - 1) % SIZE);
            let after = at(lag + 1);
            if peak <= lowest || before > peak || after > peak {
                continue;
            }
            let place = chunk + lag as i64;
            let near = i64::from(RATE / 50);
            let rival = self
                .best
                .iter()
                .position(|(other, _)| (other - place).abs() < near);
            if let Some(rival) = rival {
                if self.best[rival].1 >= peak {
                    continue;
                }
                self.best.remove(rival);
                self.fraction.remove(rival);
            }
            let bend = before - 2.0 * peak + after;
            let fraction = if bend < 0.0 {
                (0.5 * (before - after) / bend).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let rank = self.best.partition_point(|(_, other)| *other > peak);
            self.best.insert(rank, (place, peak));
            self.fraction.insert(rank, fraction);
            self.best.truncate(CANDIDATES);
            self.fraction.truncate(CANDIDATES);
        }
    }
}

fn band() -> std::ops::Range<usize> {
    let bin = |hz: usize| hz * SIZE / RATE as usize;
    bin(LOW_HZ)..bin(HIGH_HZ)
}

/// Spectrum with all amplitudes set to 1 inside the band, and to 0 outside.
fn spectrum(
    forward: &Arc<dyn Fft<f32>>,
    pcm: &mut Pcm,
    start: i64,
    length: usize,
) -> PackResult<Vec<Complex32>> {
    let mut samples = vec![0.0; length];
    pcm.read(start, &mut samples)?;
    let mut spectrum: Vec<Complex32> = samples
        .iter()
        .map(|sample| Complex32::new(*sample, 0.0))
        .collect();
    spectrum.resize(SIZE, Complex32::default());
    forward.process(&mut spectrum);
    let band = band();
    for (bin, value) in spectrum.iter_mut().enumerate() {
        let size = value.norm();
        let kept = band.contains(&bin.min(SIZE - bin)) && size > 1e-7;
        *value = if kept {
            *value / size
        } else {
            Complex32::default()
        };
    }
    Ok(spectrum)
}

/// The loudest place in each of `count` equal parts.
fn probe_places(pcm: &mut Pcm, count: u64) -> PackResult<Vec<i64>> {
    let room = pcm.frames.saturating_sub(PROBE as u64);
    let count = count.min(room / PROBE as u64 + 1);
    let hop = u64::from(RATE);
    let mut places = Vec::new();
    for part in 0..count {
        let (from, to) = (room * part / count, room * (part + 1) / count);
        let seconds = (to - from + PROBE as u64) / hop;
        let mut powers = Vec::with_capacity(seconds as usize);
        let mut samples = vec![0.0; hop as usize];
        for second in 0..seconds {
            pcm.read((from + second * hop) as i64, &mut samples)?;
            // WHY: the root keeps one bang from winning over steady speech.
            powers.push(
                samples
                    .iter()
                    .map(|sample| sample * sample)
                    .sum::<f32>()
                    .sqrt(),
            );
        }
        let width = (PROBE as u64 / hop) as usize;
        let loudest = powers
            .windows(width.min(powers.len()).max(1))
            .take(((to - from) / hop) as usize + 1)
            .map(|window| window.iter().sum::<f32>())
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0, |(second, _)| second as u64);
        places.push((from + loudest * hop).min(room) as i64);
    }
    Ok(places)
}

/// The place that most probes agree on.
fn vote(hits: &[Hit]) -> Option<Match> {
    let group_of = |leader: &Hit| -> Vec<Hit> {
        let mut group: Vec<Hit> = Vec::new();
        for hit in hits {
            let allowed = JITTER_SECONDS + MAX_DRIFT * (hit.time - leader.time).abs();
            if (hit.offset - leader.offset).abs() > allowed {
                continue;
            }
            match group.iter_mut().find(|other| other.probe == hit.probe) {
                Some(other) if other.peak < hit.peak => *other = *hit,
                Some(_) => {}
                None => group.push(*hit),
            }
        }
        group
    };
    let weight = |group: &[Hit]| group.iter().map(|hit| hit.peak).sum::<f32>();
    let groups: Vec<Vec<Hit>> = hits.iter().map(group_of).collect();
    let best = groups
        .iter()
        .max_by(|a, b| weight(a).total_cmp(&weight(b)))?;
    let evidence: f32 = best.iter().map(|hit| (hit.peak - CHANCE).max(0.0)).sum();
    if evidence < EVIDENCE {
        return None;
    }
    let line = fit(best);
    let ambiguous = groups.iter().any(|other| {
        let shares = other.iter().any(|a| {
            best.iter()
                .any(|b| a.probe == b.probe && a.offset == b.offset)
        });
        !shares && weight(other) > 0.7 * weight(best)
    });
    Some(Match {
        line,
        strength: f64::from(weight(best)) / best.len() as f64,
        probes: best.len(),
        ambiguous,
    })
}

/// Straight line through the offsets, or their mean when they are too close to show a drift.
fn fit(group: &[Hit]) -> Line {
    let weight: f64 = group.iter().map(|hit| f64::from(hit.peak)).sum();
    let mean = |value: &dyn Fn(&Hit) -> f64| {
        group
            .iter()
            .map(|hit| f64::from(hit.peak) * value(hit))
            .sum::<f64>()
            / weight
    };
    let (time, offset) = (mean(&|hit| hit.time), mean(&|hit| hit.offset));
    let spread = mean(&|hit| (hit.time - time).powi(2));
    let slope = if group.len() >= 3 && spread > 100.0 {
        mean(&|hit| (hit.time - time) * (hit.offset - offset)) / spread
    } else {
        0.0
    };
    Line {
        offset: offset - slope * time,
        rate: 1.0 + slope,
    }
}
