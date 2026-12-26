//! Edits recorded speech through its transcript, without changing the recording.

use audio_text_edit::edl::{Edl, EdlSource};
use audio_text_edit::pcm::Pcm;
use audio_text_edit::plan::{plan, Edit, Options, Plan};
use audio_text_edit::render::render;
use audio_text_edit::source::decode;
use audio_text_edit::transcript::{ms_at, Segment};
use audio_text_edit::wav::{SampleFormat, WavWriter};
use lattice_pack_sdk::{
    input, Blob, ErrorCode, Host, Outcome, OutputFile, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default)]
pub struct AudioTextEdit;

#[derive(Deserialize)]
struct PlanInput {
    transcript: Vec<Segment>,
    edits: Vec<Edit>,
    #[serde(default)]
    crossfade_ms: Option<u64>,
    #[serde(default)]
    pause_ms: Option<u64>,
    #[serde(default)]
    format: SampleFormat,
}

#[derive(Deserialize)]
struct RenderInput {
    edl: Edl,
    #[serde(default)]
    format: SampleFormat,
}

#[derive(Serialize)]
struct Rendered {
    duration_ms: u64,
    sample_rate: u32,
    channels: usize,
}

impl Pack for AudioTextEdit {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let blob = request
            .blob("audio")
            .ok_or_else(|| PackError::invalid("a recording is required").at("/inputs/audio"))?;
        match request.action.as_str() {
            "plan" => {
                let input: PlanInput = input(request)?;
                let mut pcm = decode(host, blob)?;
                Outcome::of(&planned(host, blob, &mut pcm, &input)?)
            }
            "render" => {
                let RenderInput { edl, format } = input(request)?;
                edl.check()?;
                if edl.source.sha256 != blob.sha256 {
                    return Err(PackError::new(
                        ErrorCode::Conflict,
                        "the edit was made for another recording",
                    )
                    .at("/edl/source/sha256"));
                }
                let mut pcm = decode(host, blob)?;
                let decoded = (pcm.rate, pcm.channels, pcm.frames);
                let source = &edl.source;
                if decoded != (source.sample_rate, source.channels, source.frames) {
                    return Err(
                        PackError::invalid("does not describe this recording").at("/edl/source")
                    );
                }
                let file = written(host, blob, &edl, &mut pcm, format)?;
                let mut outcome = Outcome::of(&Rendered {
                    duration_ms: ms_at(edl.frames(), pcm.rate),
                    sample_rate: pcm.rate,
                    channels: pcm.channels,
                })?;
                outcome.files.push(file);
                Ok(outcome)
            }
            "edit" => {
                let input: PlanInput = input(request)?;
                let mut pcm = decode(host, blob)?;
                let plan = planned(host, blob, &mut pcm, &input)?;
                let file = written(host, blob, &plan.edl, &mut pcm, input.format)?;
                let mut outcome = Outcome::of(&plan)?;
                outcome.files.push(file);
                Ok(outcome)
            }
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}

fn planned(host: &dyn Host, blob: &Blob, pcm: &mut Pcm, input: &PlanInput) -> PackResult<Plan> {
    let standard = Options::default();
    let source = EdlSource {
        name: blob.name.clone(),
        sha256: blob.sha256.clone(),
        sample_rate: pcm.rate,
        channels: pcm.channels,
        frames: pcm.frames,
    };
    let options = Options {
        crossfade_ms: input.crossfade_ms.unwrap_or(standard.crossfade_ms),
        pause_ms: input.pause_ms.unwrap_or(standard.pause_ms),
    };
    plan(host, source, pcm, &input.transcript, &input.edits, options)
}

fn written(
    host: &dyn Host,
    blob: &Blob,
    edl: &Edl,
    pcm: &mut Pcm,
    format: SampleFormat,
) -> PackResult<OutputFile> {
    let mut wav = WavWriter::create(pcm.channels, pcm.rate, format)?;
    render(host, edl, pcm, |samples| wav.write(samples))?;
    let stem = blob
        .name
        .rsplit_once('.')
        .map_or(blob.name.as_str(), |(stem, _)| stem);
    let name = format!("{stem}-edited.wav");
    let name = if lattice_pack_sdk::wire::is_plain_file_name(&name) {
        name
    } else {
        "edited.wav".into()
    };
    wav.finish(&name)
}
