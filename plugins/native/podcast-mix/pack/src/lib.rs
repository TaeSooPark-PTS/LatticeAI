//! Mixes voices, music and effects into a podcast at a broadcast loudness.

pub mod dynamics;
pub mod limiter;
pub mod loudness;
pub mod mix;

use audio_text_edit::pcm::Pcm;
use audio_text_edit::resample::to_rate;
use audio_text_edit::source::decode;
use audio_text_edit::transcript::ms_at;
use audio_text_edit::wav::{SampleFormat, WavWriter};
use lattice_pack_sdk::{
    input, Blob, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};

use crate::loudness::RATE;
use crate::mix::{combine, finish, master, measure, Options, Setting, Track, TrackReport};

const MAX_TRACKS: usize = 16;
const MAX_SECONDS: u64 = 6 * 3_600;

#[derive(Debug, Default)]
pub struct PodcastMix;

#[derive(Deserialize)]
#[serde(default)]
struct MixInput {
    tracks: Vec<Setting>,
    target_lufs: f64,
    true_peak_db: f64,
    music_db: f64,
    duck_db: f64,
    format: SampleFormat,
}

impl Default for MixInput {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            target_lufs: -16.0,
            true_peak_db: -1.0,
            music_db: -4.0,
            duck_db: 12.0,
            format: SampleFormat::default(),
        }
    }
}

#[derive(Serialize)]
struct NamedTrack {
    name: String,
    #[serde(flatten)]
    report: TrackReport,
}

#[derive(Serialize)]
struct Mixed {
    lufs: f64,
    error_lu: f64,
    true_peak_db: f64,
    loudness_range_lu: f64,
    short_term_max_lufs: f64,
    gain_db: f64,
    limiter_db: f64,
    passes: u32,
    duration_ms: u64,
    tracks: Vec<NamedTrack>,
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct Measured {
    lufs: Option<f64>,
    loudness_range_lu: f64,
    momentary_max_lufs: f64,
    short_term_max_lufs: f64,
    true_peak_db: f64,
    duration_ms: u64,
}

impl Pack for PodcastMix {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "mix" => mixed(host, request),
            "measure" => {
                let blob = request.blob("audio").ok_or_else(|| {
                    PackError::invalid("a recording is required").at("/inputs/audio")
                })?;
                let mut pcm = load(host, blob)?;
                let loudness = measure(host, &mut pcm)?;
                Outcome::of(&Measured {
                    lufs: loudness.integrated.map(rounded),
                    loudness_range_lu: rounded(loudness.range),
                    momentary_max_lufs: rounded(loudness.momentary_max),
                    short_term_max_lufs: rounded(loudness.short_term_max),
                    true_peak_db: rounded(loudness.true_peak),
                    duration_ms: ms_at(pcm.frames, RATE),
                })
            }
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}

fn mixed(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: MixInput = input(request)?;
    let blobs: Vec<&Blob> = request
        .blobs
        .iter()
        .filter(|blob| blob.slot == "tracks")
        .collect();
    if blobs.is_empty() || blobs.len() > MAX_TRACKS {
        return Err(
            PackError::invalid(format!("needs 1 to {MAX_TRACKS} tracks")).at("/inputs/tracks"),
        );
    }
    if input.tracks.len() > blobs.len() {
        return Err(PackError::invalid("has more settings than there are files").at("/tracks"));
    }
    let options = Options {
        target_lufs: input.target_lufs,
        true_peak_db: input.true_peak_db,
        music_db: input.music_db,
        duck_db: input.duck_db,
    };
    let mut tracks = Vec::with_capacity(blobs.len());
    let mut warnings = Vec::new();
    for (index, blob) in blobs.iter().enumerate() {
        host.progress((index * 300 / blobs.len()) as u32, &blob.name);
        let setting = input.tracks.get(index).copied().unwrap_or_default();
        let track = Track::prepare(host, load(host, blob)?, setting)?;
        if track.report.lufs.is_none() {
            warnings.push(format!("`{}` is silent", blob.name));
        }
        tracks.push(track);
    }
    let mut mix = combine(host, &mut tracks, options)?;
    let reports = tracks
        .iter()
        .zip(&blobs)
        .map(|(track, blob)| NamedTrack {
            name: blob.name.clone(),
            report: TrackReport {
                role: track.report.role,
                lufs: track.report.lufs.map(rounded),
                level_db: rounded(track.report.level_db),
                gated_percent: rounded(track.report.gated_percent),
                max_reduction_db: rounded(track.report.max_reduction_db),
            },
        })
        .collect();
    drop(tracks);
    let master = master(host, &mut mix, options)?;
    let mut wav = WavWriter::create(2, RATE, input.format)?;
    let result = finish(host, &mut mix, &master, |samples| wav.write(samples))?;
    let lufs = result
        .integrated
        .ok_or_else(|| PackError::internal("the mix became silent"))?;
    let error = lufs - options.target_lufs;
    if error.abs() > 0.5 {
        warnings.push(format!(
            "the result is {:.1} LU away from the target",
            error.abs()
        ));
    }
    if master.limiter_db > 9.0 {
        warnings.push("the limiter works hard; a lower target will sound better".into());
    }
    let mut outcome = Outcome::of(&Mixed {
        lufs: rounded(lufs),
        error_lu: rounded(error),
        true_peak_db: rounded(result.true_peak),
        loudness_range_lu: rounded(result.range),
        short_term_max_lufs: rounded(result.short_term_max),
        gain_db: rounded(master.gain_db),
        limiter_db: rounded(master.limiter_db),
        passes: master.passes,
        duration_ms: ms_at(mix.frames, RATE),
        tracks: reports,
        warnings,
    })?;
    outcome.files.push(wav.finish("mix.wav")?);
    Ok(outcome)
}

fn load(host: &dyn Host, blob: &Blob) -> PackResult<Pcm> {
    let pcm = decode(host, blob)?;
    if pcm.channels > 2 {
        return Err(PackError::unsupported(format!(
            "`{}` has {} channels; mono and stereo work",
            blob.name, pcm.channels
        )));
    }
    if pcm.frames > u64::from(pcm.rate) * MAX_SECONDS {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!("`{}` is longer than 6 hours", blob.name),
        ));
    }
    to_rate(host, pcm, RATE)
}

fn rounded(value: f64) -> f64 {
    (value * 100.0).round() / 100.0 + 0.0
}
