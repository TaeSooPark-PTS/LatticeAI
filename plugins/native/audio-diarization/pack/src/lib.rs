//! Finds out who speaks when in a recording. The model that compares voices runs in the shared
//! inference process of the application.

pub mod cluster;
pub mod features;
pub mod prints;
pub mod score;

use std::ops::Range;

use audio_text_edit::pcm::Pcm;
use audio_text_edit::resample::to_rate;
use audio_text_edit::source::decode;
use audio_text_edit::work::checkpoint;
use lattice_pack_sdk::{
    input, read_all, Bytes, Content, EffectRequest, ErrorCode, Host, InferenceRequest, Outcome,
    OutputFile, Pack, PackError, PackResult, Request, Tensor, TensorElement,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::cluster::{cluster, dot, unit};
use crate::features::{level, likely, speech, Features, BINS, HOP, RATE};
use crate::prints::{all, forget, save, Voice};
use crate::score::Turn;

/// Name of the speaker model in the inference process. It takes `feats` with the shape
/// `[1, frames, 80]` and gives one vector for the voice.
pub const MODEL: &str = "speaker-embedding";

/// Name of the model that hears speech. It takes `sound` with the shape `[windows, 512]` and gives
/// the chance of speech in every window.
pub const LISTENER: &str = "speech-activity";
const HEARD: usize = 512;
/// Steps that the listener hears in one call, 1,920 whole windows.
const LISTEN: usize = 6_144;
/// Steps that it hears again before them, because every call starts without a memory.
const AGAIN: usize = 160;

const MAX_SECONDS: f64 = 4.0 * 3_600.0;
/// Steps of 10 ms that one vector covers, and between two vectors.
const WINDOW: usize = 150;
const SHIFT: usize = 75;
/// Shortest piece that says something about a voice.
const LEAST: usize = 40;
const LEAST_PRINT: usize = 300;
/// How alike a voice has to be to a kept one to get its name.
const KNOWN: f32 = 0.45;

/// The pack.
#[derive(Debug, Default)]
pub struct AudioDiarization;

#[derive(Deserialize)]
struct DiarizeInput {
    #[serde(default)]
    speakers: Option<usize>,
    #[serde(default = "usual_likeness")]
    likeness: f32,
    #[serde(default)]
    recognize: bool,
}

fn usual_likeness() -> f32 {
    0.25
}

#[derive(Deserialize)]
struct RememberInput {
    name: String,
    start_ms: u64,
    end_ms: u64,
    consented: bool,
}

#[derive(Deserialize)]
struct ForgetInput {
    name: String,
}

#[derive(Deserialize)]
struct ScoreInput {
    #[serde(default)]
    collar_ms: u64,
}

#[derive(Serialize)]
struct Speaker {
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    speech_ms: u64,
    turns: usize,
}

/// A recording with one channel at the rate of the model.
struct Sound {
    pcm: Pcm,
    steps: usize,
}

impl Sound {
    fn open(host: &dyn Host, request: &Request) -> PackResult<Self> {
        let blob = request
            .blob("recording")
            .ok_or_else(|| PackError::invalid("a recording is required").at("/inputs/recording"))?;
        let pcm = decode(host, blob)?;
        if pcm.seconds() > MAX_SECONDS {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "a recording may last 4 hours",
            ));
        }
        let pcm = to_rate(host, pcm, RATE)?;
        let steps = pcm.frames as usize / HOP;
        Ok(Self { pcm, steps })
    }

    /// Samples of some steps, and the little that the last frame needs after them.
    fn samples(&mut self, steps: Range<usize>) -> PackResult<Vec<f32>> {
        let channels = self.pcm.channels;
        let count = (steps.end - steps.start) * HOP;
        let mut samples = vec![0.0; count * channels];
        self.pcm.read((steps.start * HOP) as i64, &mut samples)?;
        let mix = |frame: &[f32]| frame.iter().sum::<f32>() / channels as f32;
        Ok(samples.chunks_exact(channels).map(mix).collect())
    }

    /// The chance of speech in every step, or nothing while the model for it is not installed.
    fn heard(&mut self, host: &dyn Host) -> PackResult<Option<Vec<f32>>> {
        let mut chances = Vec::with_capacity(self.steps);
        for start in (0..self.steps).step_by(LISTEN) {
            checkpoint(host)?;
            let from = start.saturating_sub(AGAIN);
            let end = (start + LISTEN).min(self.steps);
            let mut samples = self.samples(from..end)?;
            samples.resize(samples.len().next_multiple_of(HEARD), 0.0);
            let windows = samples.len() / HEARD;
            let answer = infer(host, LISTENER, "sound", &[windows, HEARD], &samples);
            let answer = match answer {
                Err(error) if error.code == ErrorCode::Unavailable => return Ok(None),
                answer => answer?,
            };
            if answer.len() != windows {
                return Err(odd());
            }
            let at = |step: usize| answer[((step - from) * HOP + HOP / 2) / HEARD];
            chances.extend((start..end).map(at));
        }
        Ok(Some(chances))
    }

    fn speech(&mut self, host: &dyn Host) -> PackResult<Vec<Range<usize>>> {
        if let Some(chances) = self.heard(host)? {
            let ranges = likely(&chances).into_iter();
            return Ok(ranges.map(|(start, end)| start..end).collect());
        }
        let mut levels = Vec::with_capacity(self.steps);
        for start in (0..self.steps).step_by(6_000) {
            checkpoint(host)?;
            let samples = self.samples(start..(start + 6_000).min(self.steps))?;
            levels.extend(samples.as_chunks::<HOP>().0.iter().map(|step| level(step)));
        }
        Ok(speech(&levels)
            .into_iter()
            .map(|(start, end)| start..end)
            .collect())
    }
}

fn odd() -> PackError {
    PackError::internal("a voice model answered in an unknown way")
}

/// Asks a model one question with numbers and takes its numbers.
fn infer(
    host: &dyn Host,
    model: &str,
    name: &str,
    shape: &[usize],
    values: &[f32],
) -> PackResult<Vec<f32>> {
    let bytes = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let answer = host.infer(&InferenceRequest {
        model: model.into(),
        inputs: vec![Tensor {
            name: name.into(),
            element: TensorElement::F32,
            shape: shape.iter().map(|side| *side as u64).collect(),
            data: Content::Inline(Bytes(bytes)),
        }],
    })?;
    let tensor = answer.first().ok_or_else(odd)?;
    let Content::Inline(Bytes(bytes)) = &tensor.data else {
        return Err(odd());
    };
    let (parts, rest) = bytes.as_chunks::<4>();
    let size = tensor
        .shape
        .iter()
        .try_fold(1_u64, |size, side| size.checked_mul(*side));
    if tensor.element != TensorElement::F32 || !rest.is_empty() || size != Some(parts.len() as u64)
    {
        return Err(odd());
    }
    Ok(parts
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect())
}

/// Asks the model for the direction of a voice.
fn voice(host: &dyn Host, features: &Features, samples: &[f32]) -> PackResult<Option<Vec<f32>>> {
    let values = features.of(samples);
    let answer = infer(
        host,
        MODEL,
        "feats",
        &[1, values.len() / BINS, BINS],
        &values,
    )?;
    if !(2..=4_096).contains(&answer.len()) {
        return Err(odd());
    }
    Ok(unit(&answer))
}

/// Pieces of a range that each get a vector.
fn windows(range: &Range<usize>) -> Vec<Range<usize>> {
    let length = range.end - range.start;
    if length <= WINDOW {
        return vec![range.clone()];
    }
    let count = (length - WINDOW).div_ceil(SHIFT) + 1;
    let start = |place: usize| range.start + (place * SHIFT).min(length - WINDOW);
    (0..count)
        .map(|place| start(place)..start(place) + WINDOW)
        .collect()
}

fn label(voice: usize) -> String {
    let letter = char::from(b'A' + (voice % 26) as u8);
    if voice < 26 {
        letter.into()
    } else {
        format!("{letter}{}", voice / 26)
    }
}

/// Gives every step to the voice of the nearest piece and joins what belongs together.
fn turns(speech: &[Range<usize>], pieces: &[(Range<usize>, usize)]) -> Vec<Turn> {
    let mut turns: Vec<(Range<usize>, usize)> = Vec::new();
    for range in speech {
        let inside = pieces
            .iter()
            .filter(|(piece, _)| piece.start >= range.start && piece.end <= range.end);
        let inside: Vec<_> = inside.collect();
        let mut start = range.start;
        for (place, (piece, voice)) in inside.iter().enumerate() {
            let middle = |piece: &Range<usize>| (piece.start + piece.end) / 2;
            let end = inside
                .get(place + 1)
                .map_or(range.end, |(next, _)| (middle(piece) + middle(next)) / 2);
            match turns.last_mut() {
                Some((last, before)) if before == voice && start <= last.end + 50 => last.end = end,
                _ => turns.push((start..end, *voice)),
            }
            start = end;
        }
    }
    let turn = |(steps, voice): (Range<usize>, usize)| Turn {
        start_ms: steps.start as u64 * 10,
        end_ms: steps.end as u64 * 10,
        speaker: label(voice),
    };
    turns.into_iter().map(turn).collect()
}

fn diarize(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: DiarizeInput = input(request)?;
    let mut sound = Sound::open(host, request)?;
    let speech = sound.speech(host)?;
    let wanted: Vec<Range<usize>> = speech
        .iter()
        .flat_map(windows)
        .filter(|piece| piece.len() >= LEAST)
        .collect();
    let features = Features::default();
    let mut vectors = Vec::with_capacity(wanted.len());
    let mut pieces = Vec::with_capacity(wanted.len());
    for (place, piece) in wanted.iter().enumerate() {
        checkpoint(host)?;
        if let Some(vector) = voice(host, &features, &sound.samples(piece.clone())?)? {
            vectors.push(vector);
            pieces.push(piece.clone());
        }
        host.progress((place * 1_000 / wanted.len()) as u32, "voices");
    }
    if vectors
        .iter()
        .any(|vector| vector.len() != vectors[0].len())
    {
        return Err(PackError::internal(
            "the speaker model changed while it was used",
        ));
    }
    let voices = cluster(&vectors, input.likeness, input.speakers);
    let labelled: Vec<(Range<usize>, usize)> =
        pieces.into_iter().zip(voices.iter().copied()).collect();
    let turns = turns(&speech, &labelled);
    let known = if input.recognize {
        all(host)?
    } else {
        Vec::new()
    };
    let count = voices.iter().max().map_or(0, |most| most + 1);
    let mut names: Vec<Option<(f32, String)>> = Vec::with_capacity(count);
    for voice in 0..count {
        let mut sum = vec![0.0; vectors[0].len()];
        for (vector, _) in vectors
            .iter()
            .zip(&voices)
            .filter(|(_, other)| **other == voice)
        {
            sum.iter_mut()
                .zip(vector)
                .for_each(|(sum, value)| *sum += value);
        }
        let mean = unit(&sum).unwrap_or(sum);
        let alike = known
            .iter()
            .filter(|voice| voice.vector.len() == mean.len());
        let alike = alike.map(|voice| (dot(&voice.vector, &mean), voice.name.clone()));
        let best = alike.max_by(|a, b| a.0.total_cmp(&b.0));
        names.push(best.filter(|(value, _)| *value >= KNOWN));
    }
    let speakers: Vec<Speaker> = (0..count)
        .map(|voice| {
            let label = label(voice);
            let own = || turns.iter().filter(|turn| turn.speaker == label);
            let name = names[voice].as_ref().filter(|(value, name)| {
                let others = names.iter().flatten();
                others
                    .filter(|(_, other)| other == name)
                    .all(|(other, _)| other <= value)
            });
            Speaker {
                name: name.map(|(_, name)| name.clone()),
                speech_ms: own().map(|turn| turn.end_ms - turn.start_ms).sum(),
                turns: own().count(),
                label,
            }
        })
        .collect();
    let name = request
        .blob("recording")
        .map_or("recording", |blob| &blob.name);
    let file = score::write(name, &turns);
    let mut outcome = Outcome::json(json!({
        "duration_ms": sound.steps as u64 * 10,
        "speakers": speakers,
        "turns": turns,
    }));
    outcome.files.push(OutputFile {
        name: "turns.rttm".into(),
        media_type: "text/plain".into(),
        content: Content::Inline(Bytes(file.into_bytes())),
    });
    Ok(outcome)
}

fn remember(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: RememberInput = input(request)?;
    let name = input.name.trim().to_owned();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(PackError::invalid("write the name in one line").at("/name"));
    }
    if !input.consented {
        return Err(
            PackError::denied("a voice is kept only if the person agreed").at("/consented"),
        );
    }
    let blob = request.blob("recording");
    let recording = blob.map_or(String::new(), |blob| blob.sha256.clone());
    let recording_name = blob.map_or(String::new(), |blob| blob.name.clone());
    let seconds = input.end_ms.saturating_sub(input.start_ms) as f64 / 1_000.0;
    let summary = if request.locale.starts_with("ko") {
        format!("{name}님의 목소리 특징({seconds:.1}초)을 이 작업 공간에 저장합니다. 목소리로 사람을 알아볼 수 있는 생체 정보입니다.")
    } else {
        format!("Keep the voiceprint of {name} ({seconds:.1} s) in this workspace. It can identify the person.")
    };
    let grant = host.authorize(&EffectRequest {
        kind: "voiceprint.store".into(),
        summary,
        payload: json!({
            "name": name,
            "recording": recording_name,
            "sha256": recording,
            "start_ms": input.start_ms,
            "end_ms": input.end_ms,
        }),
    })?;
    if grant.id.is_empty() {
        return Err(PackError::denied("this was not approved"));
    }
    let mut sound = Sound::open(host, request)?;
    let part = (input.start_ms / 10) as usize..((input.end_ms / 10) as usize).min(sound.steps);
    if part.start + LEAST_PRINT > part.end || part.len() > 30_000 {
        return Err(
            PackError::invalid("name 3 seconds to 5 minutes inside of the recording").at("/end_ms"),
        );
    }
    let features = Features::default();
    let mut sum: Vec<f32> = Vec::new();
    for piece in windows(&part) {
        checkpoint(host)?;
        let samples = sound.samples(piece)?;
        if level(&samples) < -50.0 {
            continue;
        }
        if let Some(vector) = voice(host, &features, &samples)? {
            sum.resize(vector.len(), 0.0);
            sum.iter_mut()
                .zip(vector)
                .for_each(|(sum, value)| *sum += value);
        }
    }
    let vector = unit(&sum)
        .ok_or_else(|| PackError::invalid("nobody speaks in this part").at("/start_ms"))?;
    save(
        host,
        &Voice {
            name: name.clone(),
            at_ms: request.now_ms,
            grant: grant.id,
            recording,
            vector,
        },
    )?;
    Ok(Outcome::json(json!({"name": name})))
}

fn compare(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: ScoreInput = input(request)?;
    let read = |slot: &str| {
        let field = format!("/inputs/{slot}");
        let blob = request
            .blob(slot)
            .ok_or_else(|| PackError::invalid("a file is missing").at(&field))?;
        let bytes = read_all(host, blob, 8 * 1024 * 1024)?;
        let text = String::from_utf8(bytes)
            .map_err(|_| PackError::invalid("the file is not text").at(&field))?;
        score::read(&text, &field)
    };
    Outcome::of(&score::score(
        &read("truth")?,
        &read("found")?,
        input.collar_ms,
    )?)
}

impl Pack for AudioDiarization {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "diarize" => diarize(host, request),
            "remember" => remember(host, request),
            "voices" => {
                let voices = all(host)?;
                let shown = voices
                    .iter()
                    .map(|voice| json!({"name": voice.name, "at_ms": voice.at_ms}));
                Ok(Outcome::json(json!({"voices": shown.collect::<Vec<_>>()})))
            }
            "forget" => {
                let input: ForgetInput = input(request)?;
                Ok(Outcome::json(
                    json!({"forgotten": forget(host, input.name.trim())?}),
                ))
            }
            "score" => compare(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
