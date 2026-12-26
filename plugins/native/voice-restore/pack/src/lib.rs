//! Restores recordings of speech: cut-off waves, steady noise and, with a model, reverberation. The
//! recording itself never changes. Every result is a new file.

pub mod clip;
pub mod measure;
pub mod neural;
pub mod noise;
pub mod spectrum;

use audio_text_edit::pcm::Pcm;
use audio_text_edit::resample::to_rate;
use audio_text_edit::source::decode;
use audio_text_edit::wav::{SampleFormat, WavWriter};
use audio_text_edit::work::checkpoint;
use lattice_pack_sdk::{
    input, ErrorCode, Host, Outcome, OutputFile, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::measure::{level, si_sdr};
use crate::spectrum::Spectrum;

const MAX_SECONDS: f64 = 3_600.0;
const MAX_SAMPLES: u64 = 48_000 * 3_600;

/// The pack.
#[derive(Debug, Default)]
pub struct VoiceRestore;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Method {
    /// Lowers steady noise by its measured level. Needs no model.
    #[default]
    Steady,
    /// Takes noise and reverberation away with the installed speech model.
    Neural,
    Off,
}

#[derive(Deserialize)]
struct RestoreInput {
    #[serde(default)]
    noise: Method,
    #[serde(default = "yes")]
    clipping: bool,
    #[serde(default = "usual_reduction")]
    reduction_db: f32,
    #[serde(default)]
    format: SampleFormat,
}

fn yes() -> bool {
    true
}

fn usual_reduction() -> f32 {
    18.0
}

#[derive(Deserialize)]
struct ListenInput {
    #[serde(default)]
    start_ms: u64,
    #[serde(default = "usual_length")]
    length_ms: u64,
}

fn usual_length() -> u64 {
    10_000
}

/// Channels of a recording, each in one piece.
struct Sound {
    rate: u32,
    channels: Vec<Vec<f32>>,
}

impl Sound {
    fn open(host: &dyn Host, request: &Request, slot: &str) -> PackResult<Self> {
        let blob = request.blob(slot).ok_or_else(|| {
            PackError::invalid("a recording is required").at(format!("/inputs/{slot}"))
        })?;
        let mut pcm = decode(host, blob)?;
        if pcm.seconds() > MAX_SECONDS || pcm.frames * pcm.channels as u64 > MAX_SAMPLES {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "a recording may last one hour, or half an hour in stereo",
            ));
        }
        let samples = pcm.to_vec()?;
        let channel = |channel: usize| {
            samples
                .iter()
                .skip(channel)
                .step_by(pcm.channels)
                .copied()
                .collect()
        };
        Ok(Self {
            rate: pcm.rate,
            channels: (0..pcm.channels).map(channel).collect(),
        })
    }

    fn mono(&self) -> Vec<f32> {
        let count = self.channels.len() as f32;
        let sum = |at: usize| self.channels.iter().map(|channel| channel[at]).sum::<f32>();
        (0..self.channels[0].len())
            .map(|at| sum(at) / count)
            .collect()
    }

    fn write(&self, name: &str, format: SampleFormat) -> PackResult<OutputFile> {
        let mut wav = WavWriter::create(self.channels.len(), self.rate, format)?;
        for at in 0..self.channels[0].len() {
            let frame: Vec<f32> = self.channels.iter().map(|channel| channel[at]).collect();
            wav.write(&frame)?;
        }
        wav.finish(name)
    }
}

fn converted(host: &dyn Host, samples: &[f32], from: u32, to: u32) -> PackResult<Vec<f32>> {
    to_rate(host, Pcm::from_samples(samples, 1, from)?, to)?.to_vec()
}

fn steady(host: &dyn Host, samples: &[f32], rate: u32, least: f32) -> PackResult<Vec<f32>> {
    let spectrum = Spectrum::new((rate as usize / 32).next_power_of_two());
    let mut frames = spectrum.split(samples);
    checkpoint(host)?;
    let floor = noise::floor(&frames);
    let hop = spectrum.hop() as f32 / rate as f32;
    noise::reduce(&mut frames, &floor, least, hop);
    Ok(spectrum.join(&frames, samples.len()))
}

/// Cleans the band that the model knows. What lies above follows the loudness of its upper half.
fn neural(host: &dyn Host, samples: &[f32], rate: u32, least: f32) -> PackResult<Vec<f32>> {
    let low = converted(host, samples, rate, neural::RATE)?;
    let spectrum = Spectrum::new(neural::SIZE);
    let frames = spectrum.split(&low);
    let clean = neural::enhance(host, &frames, |at| {
        checkpoint(host)?;
        host.progress((at * 1_000 / frames.len()) as u32, "noise");
        Ok(())
    })?;
    let upper = neural::SIZE / 4..neural::SIZE / 2 - 16;
    let gains: Vec<f32> = frames
        .iter()
        .zip(&clean)
        .map(|(before, after)| {
            let power = |frame: &[rustfft::num_complex::Complex<f32>]| {
                frame[upper.clone()]
                    .iter()
                    .map(|value| value.norm_sqr())
                    .sum::<f32>()
            };
            (power(after) / power(before).max(1e-9))
                .sqrt()
                .clamp(least, 1.0)
        })
        .collect();
    let kept = least.min(1.0);
    let cleaned = spectrum.join(&clean, low.len());
    if rate <= neural::RATE {
        let mut out = converted(host, &cleaned, neural::RATE, rate)?;
        out.resize(samples.len(), 0.0);
        return Ok(mixed(&out, samples, kept));
    }
    let cleaned = converted(host, &cleaned, neural::RATE, rate)?;
    let low = converted(host, &low, neural::RATE, rate)?;
    let hop = spectrum.hop() as f32 * rate as f32 / neural::RATE as f32;
    let at = |list: &[f32], place: usize| list.get(place).copied().unwrap_or(0.0);
    let out: Vec<f32> = samples
        .iter()
        .enumerate()
        .map(|(place, sample)| {
            let position = place as f32 / hop;
            let number = position as usize;
            let share = position - number as f32;
            let (one, next) = (at(&gains, number), at(&gains, number + 1));
            let gain = one + (next - one) * share;
            at(&cleaned, place) + gain * (sample - at(&low, place))
        })
        .collect();
    Ok(mixed(&out, samples, kept))
}

/// Keeps a little of the recording, so that the place still sounds real.
fn mixed(clean: &[f32], samples: &[f32], kept: f32) -> Vec<f32> {
    let pairs = clean.iter().zip(samples);
    pairs
        .map(|(clean, sample)| clean + kept * (sample - clean))
        .collect()
}

fn restore(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: RestoreInput = input(request)?;
    let mut sound = Sound::open(host, request, "recording")?;
    let least = 10_f32.powf(-input.reduction_db / 20.0);
    let before = level(&sound.mono());
    let mut repaired = 0;
    for channel in &mut sound.channels {
        checkpoint(host)?;
        if input.clipping {
            repaired += clip::repair(channel);
        }
        *channel = match input.noise {
            Method::Steady => steady(host, channel, sound.rate, least)?,
            Method::Neural => neural(host, channel, sound.rate, least)?,
            Method::Off => std::mem::take(channel),
        };
    }
    let samples = sound.channels.iter().flatten();
    let peak = samples.fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    // WHY: rebuilt waves are higher than the limit that cut them, so the whole sound gets lower.
    let gain = if peak > 0.98 { 0.98 / peak } else { 1.0 };
    for sample in sound.channels.iter_mut().flatten() {
        *sample *= gain;
    }
    let mut outcome = Outcome::json(json!({
        "noise": input.noise,
        "repaired_samples": repaired,
        "level_before_db": rounded(before),
        "level_after_db": rounded(level(&sound.mono())),
        "gain_db": rounded(20.0 * f64::from(gain).log10()),
        "duration_ms": sound.channels[0].len() as u64 * 1_000 / u64::from(sound.rate),
    }));
    outcome
        .files
        .push(sound.write("restored.wav", input.format)?);
    Ok(outcome)
}

/// Cuts the same part out of both recordings and makes them equally loud.
fn listen(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: ListenInput = input(request)?;
    let mut original = Sound::open(host, request, "recording")?;
    let mut restored = Sound::open(host, request, "restored")?;
    if original.rate != restored.rate || original.channels.len() != restored.channels.len() {
        return Err(PackError::invalid("the files do not belong together").at("/inputs/restored"));
    }
    let place = |ms: u64| (ms * u64::from(original.rate) / 1_000) as usize;
    let length = original.channels[0].len().min(restored.channels[0].len());
    let part =
        place(input.start_ms).min(length)..place(input.start_ms + input.length_ms).min(length);
    if part.is_empty() {
        return Err(PackError::invalid("this part lies after the end").at("/start_ms"));
    }
    for channel in original.channels.iter_mut().chain(&mut restored.channels) {
        *channel = channel[part.clone()].to_vec();
    }
    let difference = level(&original.mono()) - level(&restored.mono());
    let peak = |sound: &Sound| {
        sound
            .channels
            .iter()
            .flatten()
            .fold(1e-6_f32, |peak, sample| peak.max(sample.abs()))
    };
    let mut gains = (
        10_f32.powf(difference.clamp(-40.0, 40.0) as f32 / 40.0),
        1.0,
    );
    gains.1 = 1.0 / gains.0;
    let room = (0.98 / (peak(&restored) * gains.0))
        .min(0.98 / (peak(&original) * gains.1))
        .min(1.0);
    let scale = |sound: &mut Sound, gain: f32| {
        sound
            .channels
            .iter_mut()
            .flatten()
            .for_each(|sample| *sample *= gain * room)
    };
    scale(&mut restored, gains.0);
    scale(&mut original, gains.1);
    let mut outcome = Outcome::json(json!({
        "level_db": rounded(level(&original.mono())),
        "difference_db": rounded(difference),
        "duration_ms": part.len() as u64 * 1_000 / u64::from(original.rate),
    }));
    outcome
        .files
        .push(original.write("a-original.wav", SampleFormat::Pcm16)?);
    outcome
        .files
        .push(restored.write("b-restored.wav", SampleFormat::Pcm16)?);
    Ok(outcome)
}

fn rounded(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn compare(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let clean = Sound::open(host, request, "clean")?;
    let mut ratios = Vec::new();
    for slot in ["recording", "restored"] {
        let sound = Sound::open(host, request, slot)?;
        if sound.rate != clean.rate || sound.channels[0].len().abs_diff(clean.channels[0].len()) > 1
        {
            return Err(
                PackError::invalid("it does not belong to the clean recording")
                    .at(format!("/inputs/{slot}")),
            );
        }
        ratios.push(si_sdr(&clean.mono(), &sound.mono()));
    }
    Ok(Outcome::json(json!({
        "si_sdr_before_db": rounded(ratios[0]),
        "si_sdr_after_db": rounded(ratios[1]),
        "improvement_db": rounded(ratios[1] - ratios[0]),
    })))
}

impl Pack for VoiceRestore {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "restore" => restore(host, request),
            "listen" => listen(host, request),
            "measure" => compare(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
