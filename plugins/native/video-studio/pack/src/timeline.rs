//! The edited video as a list of frame ranges. The recording itself never changes.

use audio_text_edit::edl::{Edl, EdlSource, EDL_FORMAT};
use audio_text_edit::pcm::Pcm;
use audio_text_edit::plan::{plan, Edit, Options};
use audio_text_edit::transcript::{frame_at, ms_at, Segment};
use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use serde::{Deserialize, Serialize};

use crate::clock::Frames;
use crate::index::Source;
use crate::video::Video;

pub const TIMELINE_FORMAT: &str = "lattice.video-timeline.v1";

const MAX_CLIPS: usize = 2_000;
const MAX_FADE_MS: u64 = 1_000;

/// Frames from `start_frame` up to but not including `end_frame`, with their time stamps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub start_frame: u64,
    pub end_frame: u64,
    pub start_pts: i64,
    pub end_pts: i64,
}

impl Clip {
    fn of(frames: &Frames, start: u64, end: u64) -> Self {
        Self {
            start_frame: start,
            end_frame: end,
            start_pts: frames.pts(start),
            end_pts: frames.pts(end),
        }
    }

    pub fn frames(&self) -> u64 {
        self.end_frame - self.start_frame
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeline {
    pub schema: String,
    pub source: Source,
    /// Length of the crossfade of the sound at every cut.
    pub crossfade_ms: u64,
    pub clips: Vec<Clip>,
}

#[derive(Debug, Serialize)]
pub struct Planned {
    pub timeline: Timeline,
    /// What is heard afterwards, with the new times.
    pub transcript: Vec<Segment>,
    pub duration_ms: u64,
    pub cuts_ms: Vec<u64>,
}

impl Timeline {
    /// Checks a timeline against the video it is used with.
    pub fn check(&self, video: &Video) -> PackResult<()> {
        let problem = |field: &str, message: &str| {
            Err(PackError::invalid(message).at(format!("/timeline/{field}")))
        };
        if self.schema != TIMELINE_FORMAT {
            return problem("schema", &format!("must be `{TIMELINE_FORMAT}`"));
        }
        if self.source.sha256 != video.sha256 {
            return Err(PackError::new(
                ErrorCode::Conflict,
                "the timeline was made for another video",
            )
            .at("/timeline/source/sha256"));
        }
        if self.crossfade_ms > MAX_FADE_MS {
            return problem("crossfade_ms", "is longer than one second");
        }
        if self.clips.is_empty() || self.clips.len() > MAX_CLIPS {
            return problem("clips", &format!("needs 1 to {MAX_CLIPS} clips"));
        }
        for (number, clip) in self.clips.iter().enumerate() {
            if clip.start_frame >= clip.end_frame || clip.end_frame > video.frames.count() {
                return problem(&format!("clips/{number}"), "is not a part of the video");
            }
            if *clip != Clip::of(&video.frames, clip.start_frame, clip.end_frame) {
                return problem(
                    &format!("clips/{number}"),
                    "has time stamps that are not those of its frames",
                );
            }
        }
        Ok(())
    }

    /// The same clips as parts of the sound.
    pub fn sound(&self, frames: &Frames, pcm: &Pcm) -> Edl {
        Edl {
            schema: EDL_FORMAT.into(),
            source: sound_source(pcm),
            crossfade: frame_at(self.crossfade_ms, pcm.rate),
            clips: self
                .clips
                .iter()
                .map(|clip| audio_text_edit::edl::Clip {
                    start: frames.sample_at(clip.start_frame, pcm.rate),
                    end: frames.sample_at(clip.end_frame, pcm.rate),
                })
                .collect(),
        }
    }
}

fn sound_source(pcm: &Pcm) -> EdlSource {
    EdlSource {
        name: "sound".into(),
        sha256: String::new(),
        sample_rate: pcm.rate,
        channels: pcm.channels,
        frames: pcm.frames,
    }
}

/// Turns changes of the dialogue into a timeline. Every cut lies between two frames, near the
/// quietest place between the words.
pub fn edit(
    host: &dyn Host,
    video: &Video,
    pcm: &mut Pcm,
    transcript: &[Segment],
    edits: &[Edit],
    options: Options,
) -> PackResult<Planned> {
    let frames = &video.frames;
    let heard = plan(host, sound_source(pcm), pcm, transcript, edits, options)?;
    let us = |sample: u64| {
        i64::try_from(u128::from(sample) * 1_000_000 / u128::from(pcm.rate)).unwrap_or(i64::MAX)
    };
    let last = frames.count();
    let mut clips: Vec<Clip> = Vec::with_capacity(heard.edl.clips.len());
    let mut places = Vec::with_capacity(heard.edl.clips.len());
    let (mut planned, mut elapsed) = (0, 0);
    for clip in &heard.edl.clips {
        let end = if clip.end >= pcm.frames {
            last
        } else {
            frames.border_near(us(clip.end)).max(1)
        };
        let start = frames.border_near(us(clip.start)).min(end - 1);
        places.push((planned, clip.start, start, end, elapsed));
        planned += clip.frames();
        elapsed += frames.begins_us(end) - frames.begins_us(start);
        clips.push(Clip::of(frames, start, end));
    }
    if clips.len() > MAX_CLIPS {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!("more than {MAX_CLIPS} clips"),
        )
        .at("/edits"));
    }
    let moved = |ms: u64| {
        let sample = frame_at(ms, pcm.rate);
        let place = places.partition_point(|place| place.0 <= sample);
        let Some((planned, begins, start, end, elapsed)) = places.get(place.saturating_sub(1))
        else {
            return ms;
        };
        let source = us(begins + sample.saturating_sub(*planned));
        let (from, to) = (frames.begins_us(*start), frames.begins_us(*end));
        u64::try_from((elapsed + source.clamp(from, to) - from + 500) / 1_000).unwrap_or(0)
    };
    let mut transcript = heard.transcript;
    for segment in &mut transcript {
        segment.start_ms = moved(segment.start_ms);
        segment.end_ms = moved(segment.end_ms).max(segment.start_ms);
        for word in &mut segment.words {
            word.start_ms = moved(word.start_ms);
            word.end_ms = moved(word.end_ms).max(word.start_ms);
        }
    }
    let to_ms = |us: i64| u64::try_from((us + 500) / 1_000).unwrap_or(0);
    Ok(Planned {
        cuts_ms: places.iter().skip(1).map(|place| to_ms(place.4)).collect(),
        duration_ms: to_ms(elapsed),
        transcript,
        timeline: Timeline {
            schema: TIMELINE_FORMAT.into(),
            source: Source::of(video),
            crossfade_ms: ms_at(heard.edl.crossfade, pcm.rate),
            clips,
        },
    })
}
