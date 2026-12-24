//! Puts recordings of several cameras on one timeline and cuts between them.

pub mod container;
pub mod correlate;
pub mod edl;
pub mod switch;
pub mod sync;
pub mod timecode;

use std::io::{Seek, SeekFrom};

use audio_text_edit::pcm::{Pcm, PcmWriter, BLOCK};
use audio_text_edit::resample::to_rate;
use audio_text_edit::source::{decode_file, open};
use audio_text_edit::work::failed;
use lattice_pack_sdk::{
    input, Blob, Bytes, Content, ErrorCode, Host, Outcome, OutputFile, Pack, PackError, PackResult,
    Request,
};
use serde::{Deserialize, Serialize};

use crate::container::read_times;
use crate::correlate::RATE;
use crate::edl::Event;
use crate::switch::{choose, rate, STEPS_PER_SECOND};
use crate::sync::{loudness_steps, pick_reference, sync, Angle, Method, Placed, Source};
use crate::timecode::{Rate, Timecode};

const MAX_ANGLES: usize = 16;

#[derive(Debug, Default)]
pub struct VideoMulticam;

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
struct AngleInput {
    timecode: Option<String>,
    frame_rate: Option<String>,
}

#[derive(Deserialize)]
#[serde(default)]
struct SyncInput {
    angles: Vec<AngleInput>,
    reference: Option<usize>,
    frame_rate: Option<String>,
    method: Method,
    min_shot_ms: u64,
    wide: Option<usize>,
}

impl Default for SyncInput {
    fn default() -> Self {
        Self {
            angles: Vec::new(),
            reference: None,
            frame_rate: None,
            method: Method::Auto,
            min_shot_ms: 2_000,
            wide: None,
        }
    }
}

#[derive(Serialize)]
struct AngleOutput {
    name: String,
    method: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    offset_frames: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    offset_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drift_ppm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    strength: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timecode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timecode_error_frames: Option<f64>,
}

#[derive(Serialize)]
struct Shot {
    /// Number of the angle, or `null` where no angle has a picture.
    angle: Option<usize>,
    start_frame: i64,
    end_frame: i64,
    /// Frame of the angle at the beginning of the shot, counted at the rate of the timeline.
    source_frame: i64,
}

#[derive(Serialize)]
struct Synced {
    frame_rate: String,
    reference: usize,
    angles: Vec<AngleOutput>,
    shots: Vec<Shot>,
    warnings: Vec<String>,
}

impl Pack for VideoMulticam {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let input: SyncInput = input(request)?;
        let blobs: Vec<&Blob> = request
            .blobs
            .iter()
            .filter(|blob| blob.slot == "angles")
            .collect();
        check(&input, blobs.len())?;
        let mut warnings = Vec::new();
        let mut angles = Vec::with_capacity(blobs.len());
        for (index, blob) in blobs.iter().enumerate() {
            host.progress((index * 200 / blobs.len()) as u32, &blob.name);
            let given = input.angles.get(index).cloned().unwrap_or_default();
            let angle =
                load(host, blob, &given, input.method, &mut warnings).map_err(
                    |error| match &error.field {
                        Some(field) => {
                            let field = format!("/angles/{index}/{field}");
                            error.at(field)
                        }
                        None => error,
                    },
                )?;
            angles.push(angle);
        }
        let rate = match &input.frame_rate {
            Some(name) => Rate::parse(name).map_err(|error| error.at("/frame_rate"))?,
            None => angles
                .iter()
                .find_map(|angle| angle.frame_rate)
                .unwrap_or(Rate {
                    numerator: 25,
                    denominator: 1,
                }),
        };
        let reference = input.reference.unwrap_or_else(|| pick_reference(&angles));
        let placed = sync(host, &mut angles, reference, input.method)?;
        if placed.iter().flatten().count() < 2 {
            return Err(PackError::new(
                ErrorCode::NotFound,
                "the angles share neither sound nor timecode",
            ));
        }
        warn(&angles, &placed, rate, &mut warnings);
        let shots = cut(&mut angles, &placed, rate, &input)?;
        let file = OutputFile {
            name: "multicam.edl".into(),
            media_type: "text/plain".into(),
            content: Content::Inline(Bytes(
                edl::write("multicam", &events(&angles, &shots, rate)).into_bytes(),
            )),
        };
        let mut outcome = Outcome::of(&Synced {
            frame_rate: rate.name(),
            reference,
            angles: angles
                .iter()
                .zip(&placed)
                .map(|(angle, placed)| describe(angle, placed.as_ref(), rate))
                .collect(),
            shots,
            warnings,
        })?;
        outcome.files.push(file);
        Ok(outcome)
    }
}

fn check(input: &SyncInput, count: usize) -> PackResult<()> {
    if !(2..=MAX_ANGLES).contains(&count) {
        return Err(
            PackError::invalid(format!("needs 2 to {MAX_ANGLES} angles")).at("/inputs/angles"),
        );
    }
    if input.angles.len() > count {
        return Err(PackError::invalid("has more entries than there are files").at("/angles"));
    }
    for (field, index) in [("/reference", input.reference), ("/wide", input.wide)] {
        if index.is_some_and(|index| index >= count) {
            return Err(PackError::invalid("is not the number of a file").at(field));
        }
    }
    Ok(())
}

fn load(
    host: &dyn Host,
    blob: &Blob,
    given: &AngleInput,
    method: Method,
    warnings: &mut Vec<String>,
) -> PackResult<Angle> {
    let (mut file, _copy) = open(host, blob)?;
    let times = read_times(&mut file);
    let frame_rate = match &given.frame_rate {
        Some(name) => Some(Rate::parse(name).map_err(|error| error.at("frame_rate"))?),
        None => times.frame_rate,
    };
    let timecode = match &given.timecode {
        Some(text) => {
            let rate = frame_rate.ok_or_else(|| {
                PackError::invalid("a timecode needs the frame rate of its file").at("frame_rate")
            })?;
            Some(Timecode::parse(text, rate).map_err(|error| error.at("timecode"))?)
        }
        None => times.timecode,
    };
    let mut seconds = times.seconds;
    let mut sound = None;
    if method != Method::Timecode || seconds.is_none() {
        file.seek(SeekFrom::Start(0))
            .map_err(|error| failed(&error))?;
        match decode_file(host, &blob.name, file) {
            Ok(pcm) => {
                seconds = seconds.or(Some(pcm.seconds() + times.sound_start));
                sound = Some(to_rate(host, mono(pcm)?, RATE)?);
            }
            Err(error)
                if matches!(error.code, ErrorCode::InvalidInput | ErrorCode::Unsupported) =>
            {
                warnings.push(error.message);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(Angle {
        name: blob.name.clone(),
        sound,
        sound_start: times.sound_start,
        seconds: seconds.unwrap_or(0.0),
        frame_rate,
        timecode,
        day_seconds: times.day_seconds,
    })
}

fn mono(mut pcm: Pcm) -> PackResult<Pcm> {
    if pcm.channels == 1 {
        return Ok(pcm);
    }
    let mut writer = PcmWriter::create(1, pcm.rate)?;
    let mut samples = vec![0.0; BLOCK * pcm.channels];
    let mut at = 0;
    while at < pcm.frames {
        let count = (pcm.frames - at).min(BLOCK as u64);
        let part = &mut samples[..count as usize * pcm.channels];
        pcm.read(at as i64, part)?;
        let mixed: Vec<f32> = part
            .chunks_exact(pcm.channels)
            .map(|frame| frame.iter().sum::<f32>() / frame.len() as f32)
            .collect();
        writer.write(&mixed)?;
        at += count;
    }
    writer.finish()
}

fn warn(angles: &[Angle], placed: &[Option<Placed>], rate: Rate, warnings: &mut Vec<String>) {
    for (angle, placed) in angles.iter().zip(placed) {
        let name = &angle.name;
        let Some(placed) = placed else {
            warnings.push(format!(
                "`{name}` fits nowhere: no common sound and no timecode"
            ));
            continue;
        };
        if let Source::Audio(found) = placed.source {
            if found.ambiguous {
                warnings.push(format!("`{name}` fits in more than one place; check it"));
            }
            let drift = (placed.line.rate - 1.0).abs() * angle.seconds * rate.fps();
            if drift > 0.5 {
                warnings.push(format!(
                    "the clock of `{name}` drifts {drift:.1} frames; the shots allow for that"
                ));
            }
        }
        if let Some(error) = placed.timecode_error {
            let frames = error.abs() * rate.fps();
            if frames > 1.0 {
                warnings.push(format!(
                    "the timecode of `{name}` is {frames:.1} frames away from its sound"
                ));
            }
        }
    }
}

fn describe(angle: &Angle, placed: Option<&Placed>, rate: Rate) -> AngleOutput {
    let rounded = |value: f64, digits: i32| {
        let scale = 10.0_f64.powi(digits);
        (value * scale).round() / scale + 0.0
    };
    let found = match placed.map(|placed| placed.source) {
        Some(Source::Audio(found)) => Some(found),
        _ => None,
    };
    AngleOutput {
        name: angle.name.clone(),
        method: match placed.map(|placed| placed.source) {
            None => "none",
            Some(Source::Reference) => "reference",
            Some(Source::Audio(_)) => "audio",
            Some(Source::Timecode) => "timecode",
        },
        offset_frames: placed.map(|placed| rate.frame_at(placed.line.offset)),
        offset_ms: placed.map(|placed| rounded(placed.line.offset * 1_000.0, 1)),
        drift_ppm: found
            .and(placed)
            .map(|placed| rounded((placed.line.rate - 1.0) * 1e6, 0)),
        strength: found.map(|found| rounded(found.strength, 0)),
        timecode: angle.timecode.map(|timecode| timecode.to_string()),
        timecode_error_frames: placed
            .and_then(|placed| placed.timecode_error)
            .map(|error| rounded(error * rate.fps(), 1)),
    }
}

fn cut(
    angles: &mut [Angle],
    placed: &[Option<Placed>],
    rate_of_frames: Rate,
    input: &SyncInput,
) -> PackResult<Vec<Shot>> {
    let end = angles
        .iter()
        .zip(placed)
        .filter_map(|(angle, placed)| Some(placed.as_ref()?.line.at(angle.seconds)))
        .fold(0.0, f64::max);
    let steps = (end * STEPS_PER_SECOND).ceil() as usize;
    let mut levels = Vec::with_capacity(angles.len());
    for (angle, placed) in angles.iter_mut().zip(placed) {
        let heard = match &mut angle.sound {
            Some(sound) => loudness_steps(sound)?,
            None => Vec::new(),
        };
        let levels_of = (0..steps).map(|step| {
            let line = placed.as_ref()?.line.inverse();
            let middle = (step as f64 + 0.5) / STEPS_PER_SECOND;
            let time = line.at(middle.min(end - 1e-6));
            if !(0.0..angle.seconds).contains(&time) {
                return None;
            }
            let place = ((time - angle.sound_start) * STEPS_PER_SECOND) as usize;
            Some(heard.get(place).copied().unwrap_or(-100.0))
        });
        levels.push(levels_of.collect::<Vec<_>>());
    }
    let shortest = (input.min_shot_ms as f64 / 1_000.0 * STEPS_PER_SECOND).ceil() as usize;
    let chosen = choose(&rate(&levels, input.wide), shortest);
    let seen: Vec<Option<usize>> = chosen
        .iter()
        .enumerate()
        .map(|(step, angle)| levels[*angle][step].map(|_| *angle))
        .collect();
    let mut shots = Vec::new();
    let mut step = 0;
    for run in seen.chunk_by(|a, b| a == b) {
        let frame =
            |step: usize| rate_of_frames.frame_at((step as f64 / STEPS_PER_SECOND).min(end));
        let (start, stop) = (frame(step), frame(step + run.len()));
        step += run.len();
        let source_frame = run[0]
            .and_then(|angle| placed[angle].as_ref())
            .map_or(0, |placed| {
                let time = placed.line.inverse().at(rate_of_frames.seconds_at(start));
                rate_of_frames.frame_at(time).max(0)
            });
        if stop > start {
            shots.push(Shot {
                angle: run[0],
                start_frame: start,
                end_frame: stop,
                source_frame,
            });
        }
    }
    Ok(shots)
}

fn events(angles: &[Angle], shots: &[Shot], rate: Rate) -> Vec<Event> {
    let drop = angles
        .iter()
        .filter_map(|angle| angle.timecode)
        .any(|timecode| timecode.drop && timecode.rate == rate);
    let code = |frame: u64| Timecode { frame, rate, drop };
    let hour = if drop {
        rate.frame_at(3_600.0) as u64
    } else {
        rate.nominal() * 3_600
    };
    shots
        .iter()
        .map(|shot| {
            let angle = shot.angle.map(|angle| &angles[angle]);
            let base = angle
                .and_then(|angle| angle.timecode)
                .map_or(0, |timecode| {
                    if timecode.rate == rate {
                        timecode.frame
                    } else {
                        rate.frame_at(timecode.seconds()).max(0) as u64
                    }
                });
            Event {
                clip: angle.map(|angle| angle.name.clone()),
                source_in: code(base + shot.source_frame as u64),
                record_in: code(hour + shot.start_frame as u64),
                frames: (shot.end_frame - shot.start_frame) as u64,
            }
        })
        .collect()
}
