//! Mixes voices, music and effects, and brings the result to a loudness.

use audio_text_edit::pcm::{Pcm, PcmWriter};
use audio_text_edit::work::checkpoint;
use lattice_pack_sdk::{Host, PackError, PackResult};
use serde::{Deserialize, Serialize};

use crate::dynamics::{compress, duck, gate, levels, STEP};
use crate::limiter::Limiter;
use crate::loudness::{from_db, Biquad, Loudness, Meter, RATE};

/// Loudness that voices have before the last step. Everything else is set relative to it.
const VOICE_LUFS: f64 = -23.0;
/// Voices below this level do not turn the music down.
const SPEAKING_DB: f32 = -45.0;
const HIGH_PASS_HZ: f64 = 80.0;
const BLOCK: usize = RATE as usize / 2;
const MAX_PASSES: u32 = 12;
const LOUDNESS_TOLERANCE: f64 = 0.05;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Gets the high-pass filter, gate, compressor and an even loudness.
    #[default]
    Voice,
    /// Gets an even loudness and makes room for voices.
    Music,
    /// Is mixed as it is.
    Effects,
}

/// How one track goes into the mix.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Setting {
    pub role: Role,
    pub gain_db: f64,
    /// From -1, left, to 1, right.
    pub pan: f64,
    pub start_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub target_lufs: f64,
    pub true_peak_db: f64,
    /// Loudness of music below voices while nobody speaks.
    pub music_db: f64,
    /// How much further music goes down while somebody speaks.
    pub duck_db: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackReport {
    pub role: Role,
    /// Loudness of the recording, or `None` when it is silent.
    pub lufs: Option<f64>,
    /// Gain that evened it out.
    pub level_db: f64,
    /// Part of the time that the gate was closed.
    pub gated_percent: f64,
    /// Largest reduction by the compressor or the ducking.
    pub max_reduction_db: f64,
}

/// One track with its gain over time.
#[derive(Debug)]
pub struct Track {
    pcm: Pcm,
    setting: Setting,
    start: u64,
    /// Factor at the beginning of every millisecond.
    gains: Vec<f32>,
    speaking: Vec<bool>,
    pub report: TrackReport,
}

impl Track {
    /// Listens to a 48 kHz recording and works out its gate, loudness and compressor.
    pub fn prepare(host: &dyn Host, mut pcm: Pcm, setting: Setting) -> PackResult<Self> {
        let steps = pcm.frames.div_ceil(STEP as u64) as usize;
        let voice = setting.role == Role::Voice;
        let (powers, lufs) = listen(host, &mut pcm, voice, None)?;
        let mut curve = vec![0.0_f32; steps];
        let mut track = Self {
            pcm,
            setting,
            start: setting.start_ms * STEP as u64,
            gains: Vec::new(),
            speaking: Vec::new(),
            report: TrackReport {
                role: setting.role,
                lufs,
                level_db: 0.0,
                gated_percent: 0.0,
                max_reduction_db: 0.0,
            },
        };
        if voice {
            let raw = levels(&powers, 15);
            let gate = gate(&raw);
            let closed = gate.open.iter().filter(|open| !**open).count();
            track.report.gated_percent = 100.0 * closed as f64 / steps.max(1) as f64;
            let factors = linear(&gate.gain);
            let (_, gated) = listen(host, &mut track.pcm, true, Some(&factors))?;
            let level = gated.map_or(0.0, |lufs| VOICE_LUFS - lufs) as f32;
            let levelled: Vec<f32> = raw
                .iter()
                .zip(&gate.gain)
                .map(|(a, b)| a + b + level)
                .collect();
            let squeezed = compress(&levelled);
            for (curve, (gate, squeeze)) in curve.iter_mut().zip(gate.gain.iter().zip(&squeezed)) {
                *curve = gate + squeeze + level;
            }
            // WHY: the compressor changes the loudness a little, and not the same for every voice.
            let (_, squeezed_lufs) = listen(host, &mut track.pcm, true, Some(&linear(&curve)))?;
            let rest = squeezed_lufs.map_or(0.0, |lufs| VOICE_LUFS - lufs) as f32;
            curve.iter_mut().for_each(|gain| *gain += rest);
            track.report.level_db = f64::from(level + rest);
            track.report.max_reduction_db = deepest(&squeezed);
            track.speaking = levelled
                .iter()
                .zip(&gate.open)
                .map(|(level, open)| *open && *level > SPEAKING_DB)
                .collect();
        }
        curve
            .iter_mut()
            .for_each(|gain| *gain += setting.gain_db as f32);
        track.gains = curve;
        Ok(track)
    }

    fn end(&self) -> u64 {
        self.start + self.pcm.frames
    }

    /// Adds the part from the frame `at` to stereo samples.
    fn add(&mut self, at: u64, filters: &mut [Biquad; 2], mix: &mut [f32]) -> PackResult<()> {
        let frames = mix.len() / 2;
        let channels = self.pcm.channels;
        if at + frames as u64 <= self.start || at >= self.end() {
            return Ok(());
        }
        let mut samples = vec![0.0; frames * channels];
        self.pcm.read(at as i64 - self.start as i64, &mut samples)?;
        let left = (1.0 - self.setting.pan).min(1.0) as f32;
        let right = (1.0 + self.setting.pan).min(1.0) as f32;
        let pairs = samples
            .chunks_exact(channels)
            .zip(mix.as_chunks_mut::<2>().0);
        for (index, (frame, out)) in pairs.enumerate() {
            let Some(place) = (at + index as u64).checked_sub(self.start) else {
                continue;
            };
            let gain = gain_at(&self.gains, place);
            let mut pair = [frame[0], frame[channels - 1]];
            if self.setting.role == Role::Voice {
                for (sample, filter) in pair.iter_mut().zip(filters.iter_mut()) {
                    *sample = filter.run(f64::from(*sample)) as f32;
                }
            }
            out[0] += pair[0] * gain * left;
            out[1] += pair[1] * gain * right;
        }
        Ok(())
    }
}

fn linear(curve: &[f32]) -> Vec<f32> {
    curve
        .iter()
        .map(|db| from_db(f64::from(*db)) as f32)
        .collect()
}

fn deepest(curve: &[f32]) -> f64 {
    f64::from(-curve.iter().copied().fold(0.0, f32::min))
}

fn gain_at(gains: &[f32], frame: u64) -> f32 {
    let step = frame as usize / STEP;
    let part = (frame as usize % STEP) as f32 / STEP as f32;
    let Some(&here) = gains.get(step) else {
        return gains.last().copied().unwrap_or(0.0);
    };
    here + (gains.get(step + 1).copied().unwrap_or(here) - here) * part
}

/// Power per millisecond and loudness of a track as it sits in the mix, in the middle.
fn listen(
    host: &dyn Host,
    pcm: &mut Pcm,
    filtered: bool,
    gains: Option<&[f32]>,
) -> PackResult<(Vec<f32>, Option<f64>)> {
    let channels = pcm.channels;
    let mut filters = [Biquad::high_pass(HIGH_PASS_HZ); 2];
    let mut meter = Meter::loudness_only(channels);
    let mut powers = Vec::with_capacity(pcm.frames.div_ceil(STEP as u64) as usize);
    let mut samples = Vec::new();
    let mut at = 0;
    while at < pcm.frames {
        checkpoint(host)?;
        let count = (pcm.frames - at).min(BLOCK as u64) as usize;
        samples.resize(count * channels, 0.0);
        pcm.read(at as i64, &mut samples)?;
        for (index, frame) in samples.chunks_exact_mut(channels).enumerate() {
            let gain = gains.map_or(1.0, |gains| gain_at(gains, at + index as u64));
            for (sample, filter) in frame.iter_mut().zip(&mut filters) {
                if filtered {
                    *sample = filter.run(f64::from(*sample)) as f32;
                }
                *sample *= gain;
            }
        }
        for step in samples.chunks(STEP * channels) {
            let sum: f32 = step.iter().map(|sample| sample * sample).sum();
            powers.push(sum / step.len() as f32);
        }
        meter.push(&samples);
        at += count as u64;
    }
    let both_sides = if channels == 1 {
        10.0 * 2.0_f64.log10()
    } else {
        0.0
    };
    let loudness = meter.finish().integrated.map(|lufs| lufs + both_sides);
    Ok((powers, loudness))
}

/// Evens out the music and turns it down under the voices.
fn arrange(tracks: &mut [Track], options: Options) {
    let steps = tracks
        .iter()
        .map(|track| (track.end() as usize).div_ceil(STEP))
        .max()
        .unwrap_or(0);
    let mut speaking = vec![false; steps];
    for track in tracks.iter() {
        let start = track.start as usize / STEP;
        for (all, one) in speaking[start.min(steps)..].iter_mut().zip(&track.speaking) {
            *all |= *one;
        }
    }
    let ducked = duck(&speaking, options.duck_db as f32);
    for track in tracks {
        if track.setting.role == Role::Music {
            let wanted = VOICE_LUFS + options.music_db;
            let level = track.report.lufs.map_or(0.0, |lufs| wanted - lufs);
            track.report.level_db = level;
            let start = track.start as usize / STEP;
            let under = ducked.get(start..).unwrap_or(&[]);
            for (gain, duck) in track.gains.iter_mut().zip(under) {
                *gain += level as f32 + duck;
            }
            let heard = under.len().min(track.gains.len());
            track.report.max_reduction_db = deepest(&under[..heard]);
        }
        track.gains = linear(&track.gains);
    }
}

/// Puts all tracks together, before the last step.
pub fn combine(host: &dyn Host, tracks: &mut [Track], options: Options) -> PackResult<Pcm> {
    arrange(tracks, options);
    let frames = tracks.iter().map(Track::end).max().unwrap_or(0);
    let mut filters = vec![[Biquad::high_pass(HIGH_PASS_HZ); 2]; tracks.len()];
    let mut writer = PcmWriter::create(2, RATE)?;
    let mut mix = Vec::new();
    let mut at = 0;
    while at < frames {
        checkpoint(host)?;
        let count = (frames - at).min(BLOCK as u64) as usize;
        mix.clear();
        mix.resize(count * 2, 0.0);
        for (track, filters) in tracks.iter_mut().zip(&mut filters) {
            track.add(at, filters, &mut mix)?;
        }
        writer.write(&mix)?;
        at += count as u64;
        host.progress((300 + at * 200 / frames) as u32, "mix");
    }
    writer.finish()
}

/// Gain and ceiling that bring a mix to its target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Master {
    pub gain_db: f64,
    ceiling_db: f64,
    pub limiter_db: f64,
    pub result: Loudness,
    pub passes: u32,
}

/// Tries gains until the measured result is right.
pub fn master(host: &dyn Host, mix: &mut Pcm, options: Options) -> PackResult<Master> {
    let before = measure(host, mix)?;
    let Some(start) = before.integrated else {
        return Err(PackError::invalid("all tracks are silent").at("/inputs/tracks"));
    };
    let mut gain_db = options.target_lufs - start;
    let mut ceiling_db = options.true_peak_db - 0.02;
    let mut last: Option<(f64, f64)> = None;
    let mut best: Option<(f64, Master)> = None;
    for pass in 1..=MAX_PASSES {
        host.progress(500 + pass * 30, "loudness");
        let (result, limiter_db) = play(host, mix, gain_db, ceiling_db, |_| Ok(()))?;
        let lufs = result.integrated.unwrap_or(f64::NEG_INFINITY);
        let error = options.target_lufs - lufs;
        let above = result.true_peak - options.true_peak_db;
        let score = error.abs() + if above > 0.0 { 100.0 } else { 0.0 };
        if best.as_ref().is_none_or(|(other, _)| score < *other) {
            let master = Master {
                gain_db,
                ceiling_db,
                limiter_db,
                result,
                passes: pass,
            };
            best = Some((score, master));
        }
        if score <= LOUDNESS_TOLERANCE || !lufs.is_finite() {
            break;
        }
        let slope = last
            .map(|(gain, heard)| (lufs - heard) / (gain_db - gain))
            .filter(|slope| slope.is_finite())
            .map_or(1.0, |slope| slope.clamp(0.2, 1.0));
        last = Some((gain_db, lufs));
        gain_db += error / slope;
        if above > 0.0 {
            ceiling_db -= above + 0.02;
        }
    }
    best.map(|(_, master)| master)
        .ok_or_else(|| PackError::internal("no loudness pass ran"))
}

/// Plays the finished sound into `sink`.
pub fn finish(
    host: &dyn Host,
    mix: &mut Pcm,
    master: &Master,
    sink: impl FnMut(&[f32]) -> PackResult<()>,
) -> PackResult<Loudness> {
    host.progress(900, "write");
    Ok(play(host, mix, master.gain_db, master.ceiling_db, sink)?.0)
}

fn play(
    host: &dyn Host,
    mix: &mut Pcm,
    gain_db: f64,
    ceiling_db: f64,
    mut sink: impl FnMut(&[f32]) -> PackResult<()>,
) -> PackResult<(Loudness, f64)> {
    let mut limiter = Limiter::new(from_db(gain_db), from_db(ceiling_db));
    let mut meter = Meter::new(2);
    let mut out = Vec::new();
    each_block(host, mix, |samples, is_last| {
        out.clear();
        limiter.push(samples, &mut out);
        if is_last {
            limiter.finish(&mut out);
        }
        meter.push(&out);
        sink(&out)
    })?;
    let deepest = -20.0 * f64::from(limiter.deepest()).log10();
    Ok((meter.finish(), deepest.max(0.0)))
}

/// Measures a 48 kHz recording.
pub fn measure(host: &dyn Host, pcm: &mut Pcm) -> PackResult<Loudness> {
    let mut meter = Meter::new(pcm.channels);
    each_block(host, pcm, |samples, _| {
        meter.push(samples);
        Ok(())
    })?;
    Ok(meter.finish())
}

fn each_block(
    host: &dyn Host,
    pcm: &mut Pcm,
    mut sink: impl FnMut(&[f32], bool) -> PackResult<()>,
) -> PackResult<()> {
    let mut samples = vec![0.0; BLOCK * pcm.channels];
    let mut at = 0;
    while at < pcm.frames {
        checkpoint(host)?;
        let count = (pcm.frames - at).min(BLOCK as u64);
        let part = &mut samples[..count as usize * pcm.channels];
        pcm.read(at as i64, part)?;
        at += count;
        sink(part, at == pcm.frames)?;
    }
    Ok(())
}
