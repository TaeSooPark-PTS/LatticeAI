//! Finds scenes in a video, cuts it through its dialogue, and shows any frame exactly.

pub mod clock;
pub mod coded;
pub mod index;
pub mod live;
pub mod picture;
pub mod render;
pub mod scenes;
pub mod search;
pub mod timeline;
pub mod tools;
pub mod video;
pub mod y4m;

use audio_text_edit::plan::{Edit, Options};
use audio_text_edit::transcript::Segment;
use lattice_pack_sdk::{
    input, Bytes, Content, ErrorCode, Host, Outcome, OutputFile, Pack, PackError, PackResult,
    Request,
};
use serde::{Deserialize, Serialize};

use crate::index::{build, Index};
use crate::search::{search, Hit};
use crate::timeline::{edit, Timeline};
use crate::video::Video;

/// Largest picture inside an answer. All pictures of an index share one message.
const MAX_PICTURES_BYTES: usize = 5 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct VideoStudio;

#[derive(Deserialize)]
struct IndexInput {
    #[serde(default)]
    transcript: Vec<Segment>,
    #[serde(default = "usual_change")]
    least_change: f32,
    #[serde(default = "usual_scene")]
    min_scene_ms: u64,
    #[serde(default = "usual_picture")]
    picture_width: usize,
    #[serde(default = "usual_pictures")]
    max_pictures: usize,
}

fn usual_change() -> f32 {
    0.12
}

fn usual_scene() -> u64 {
    500
}

fn usual_picture() -> usize {
    480
}

fn usual_pictures() -> usize {
    60
}

#[derive(Deserialize)]
struct Shown {
    scene: usize,
    text: String,
}

#[derive(Deserialize)]
struct SearchInput {
    index: Index,
    query: String,
    #[serde(default)]
    shows: Vec<Shown>,
    #[serde(default = "usual_hits")]
    limit: usize,
}

fn usual_hits() -> usize {
    10
}

#[derive(Deserialize)]
struct FrameInput {
    #[serde(default)]
    frame: Option<u64>,
    #[serde(default)]
    pts: Option<i64>,
    #[serde(default)]
    ms: Option<u64>,
    #[serde(default = "full_width")]
    max_width: usize,
}

fn full_width() -> usize {
    1_920
}

#[derive(Deserialize)]
struct PlanInput {
    transcript: Vec<Segment>,
    edits: Vec<Edit>,
    #[serde(default)]
    crossfade_ms: Option<u64>,
    #[serde(default)]
    pause_ms: Option<u64>,
}

#[derive(Deserialize)]
struct RenderInput {
    timeline: Timeline,
    #[serde(default)]
    draft: bool,
}

#[derive(Deserialize)]
struct PreviewInput {
    #[serde(default)]
    start_ms: u64,
    #[serde(default = "usual_length")]
    seconds: u64,
    #[serde(default = "usual_picture")]
    max_width: usize,
}

fn usual_length() -> u64 {
    10
}

#[derive(Serialize)]
struct Indexed {
    index: Index,
    codec: String,
    decoder: &'static str,
    warnings: Vec<String>,
}

#[derive(Serialize)]
struct Found {
    hits: Vec<Hit>,
}

#[derive(Serialize)]
struct FrameOutput {
    frame: u64,
    pts: i64,
    ms: u64,
    width: usize,
    height: usize,
    decoder: &'static str,
}

#[derive(Serialize)]
struct RenderOutput {
    frames: u64,
    duration_ms: u64,
    encoder: &'static str,
    has_sound: bool,
}

impl Pack for VideoStudio {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "index" => index_video(host, request),
            "search" => find(request),
            "frame" => one_frame(host, request),
            "plan" => {
                let input: PlanInput = input(request)?;
                let video = Video::open(host, request)?;
                let mut sound = video.sound(host, request)?.ok_or_else(|| {
                    PackError::invalid("the video has no sound; add its recording")
                        .at("/inputs/sound")
                })?;
                let usual = Options::default();
                let options = Options {
                    crossfade_ms: input.crossfade_ms.unwrap_or(usual.crossfade_ms),
                    pause_ms: input.pause_ms.unwrap_or(usual.pause_ms),
                };
                Outcome::of(&edit(
                    host,
                    &video,
                    &mut sound,
                    &input.transcript,
                    &input.edits,
                    options,
                )?)
            }
            "render" => {
                let input: RenderInput = input(request)?;
                let mut video = Video::open(host, request)?;
                input.timeline.check(&video)?;
                let sound = video.sound(host, request)?;
                let has_sound = sound.is_some();
                let done = render::render(host, &mut video, sound, &input.timeline, input.draft)?;
                let mut outcome = Outcome::of(&RenderOutput {
                    frames: done.frames,
                    duration_ms: done.duration_ms,
                    encoder: done.encoder,
                    has_sound,
                })?;
                outcome.files = done.files;
                Ok(outcome)
            }
            "preview" => {
                let input: PreviewInput = input(request)?;
                let mut video = Video::open(host, request)?;
                let start = shown_at(&video, input.start_ms, "/start_ms")?;
                let end_ms = input.start_ms.saturating_add(input.seconds * 1_000);
                let end = video
                    .frames
                    .shown_at(end_ms)
                    .unwrap_or(video.frames.count())
                    .max(start + 1);
                Outcome::of(&live::play(host, &mut video, start, end, input.max_width)?)
            }
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}

fn shown_at(video: &Video, ms: u64, field: &str) -> PackResult<u64> {
    video.frames.shown_at(ms).ok_or_else(|| {
        PackError::new(ErrorCode::NotFound, "lies after the end of the video").at(field)
    })
}

fn index_video(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: IndexInput = input(request)?;
    let mut video = Video::open(host, request)?;
    let mut index = build(
        host,
        &mut video,
        &input.transcript,
        input.least_change,
        input.min_scene_ms,
    )?;
    let mut warnings = Vec::new();
    let mut files = Vec::new();
    let mut total = 0;
    let wanted = index.scenes.len().min(input.max_pictures);
    for (number, scene) in index.scenes.iter_mut().take(wanted).enumerate() {
        let picture = video
            .picture(host, scene.key_frame, input.picture_width)?
            .png()?;
        total += picture.len();
        if total > MAX_PICTURES_BYTES {
            break;
        }
        let name = format!("scene-{:04}.png", number + 1);
        files.push(OutputFile {
            name: name.clone(),
            media_type: "image/png".into(),
            content: Content::Inline(Bytes(picture)),
        });
        scene.picture = Some(name);
        host.progress(800 + ((number + 1) * 200 / wanted) as u32, "pictures");
    }
    if files.len() < index.scenes.len() {
        warnings.push(format!(
            "only the first {} of {} scenes have a picture",
            files.len(),
            index.scenes.len()
        ));
    }
    let mut outcome = Outcome::of(&Indexed {
        index,
        codec: video.codec().into(),
        decoder: video.decoder(),
        warnings,
    })?;
    outcome.files = files;
    Ok(outcome)
}

fn find(request: &Request) -> PackResult<Outcome> {
    let mut input: SearchInput = input(request)?;
    input.index.check()?;
    for (number, shown) in input.shows.into_iter().enumerate() {
        let scene = input.index.scenes.get_mut(shown.scene).ok_or_else(|| {
            PackError::invalid("the index has no such scene").at(format!("/shows/{number}/scene"))
        })?;
        scene.shows = Some(shown.text);
    }
    Outcome::of(&Found {
        hits: search(&input.index.scenes, &input.query, input.limit),
    })
}

fn one_frame(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: FrameInput = input(request)?;
    let mut video = Video::open(host, request)?;
    let missing =
        |message: &str, field: &str| Err(PackError::new(ErrorCode::NotFound, message).at(field));
    let number = match (input.frame, input.pts, input.ms) {
        (Some(frame), None, None) if frame < video.frames.count() => frame,
        (Some(_), None, None) => return missing("the video has fewer frames", "/frame"),
        (None, Some(pts), None) => match video.frames.exactly(pts) {
            Some(frame) => frame,
            None => return missing("no frame has this time stamp", "/pts"),
        },
        (None, None, Some(ms)) => shown_at(&video, ms, "/ms")?,
        _ => return Err(PackError::invalid("needs one of `frame`, `pts` and `ms`")),
    };
    let picture = video.picture(host, number, input.max_width)?;
    let mut outcome = Outcome::of(&FrameOutput {
        frame: number,
        pts: video.frames.pts(number),
        ms: video.frames.begins_ms(number),
        width: picture.width,
        height: picture.height,
        decoder: video.decoder(),
    })?;
    let png = picture.png()?;
    if png.len() > MAX_PICTURES_BYTES {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            "the picture is too large; ask for a smaller `max_width`",
        )
        .at("/max_width"));
    }
    outcome.files.push(OutputFile {
        name: "frame.png".into(),
        media_type: "image/png".into(),
        content: Content::Inline(Bytes(png)),
    });
    Ok(outcome)
}
