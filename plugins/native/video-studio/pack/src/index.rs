//! The searchable list of scenes: what is said in them and what their pictures show.

use audio_text_edit::transcript::Segment;
use lattice_pack_sdk::{Host, PackError, PackResult};
use serde::{Deserialize, Serialize};

use crate::scenes::{cuts, shown_best, Watcher};
use crate::video::Video;

pub const INDEX_FORMAT: &str = "lattice.video-index.v1";

/// The video that an index or a timeline belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub name: String,
    pub sha256: String,
    pub width: usize,
    pub height: usize,
    /// Seconds of one tick, as `num/den`.
    pub time_base: String,
    pub frames: u64,
    pub duration_ms: u64,
}

impl Source {
    pub fn of(video: &Video) -> Self {
        Self {
            name: video.name.clone(),
            sha256: video.sha256.clone(),
            width: video.width,
            height: video.height,
            time_base: format!("{}/{}", video.frames.tick.num, video.frames.tick.den),
            frames: video.frames.count(),
            duration_ms: video.frames.duration_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub start_frame: u64,
    /// Frame after the last one.
    pub end_frame: u64,
    pub start_pts: i64,
    pub end_pts: i64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub key_frame: u64,
    pub key_pts: i64,
    /// Name of the picture file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// What is said.
    #[serde(default)]
    pub text: String,
    /// What the picture shows, in the words of a person or a vision model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shows: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub schema: String,
    pub source: Source,
    pub scenes: Vec<Scene>,
}

impl Index {
    /// Checks an index that came from outside.
    pub fn check(&self) -> PackResult<()> {
        if self.schema != INDEX_FORMAT {
            return Err(PackError::invalid(format!("must be `{INDEX_FORMAT}`")).at("/index/schema"));
        }
        for (number, scene) in self.scenes.iter().enumerate() {
            let inside = (scene.start_frame..scene.end_frame).contains(&scene.key_frame);
            if !inside || scene.end_frame > self.source.frames {
                return Err(PackError::invalid("is not a part of the video")
                    .at(format!("/index/scenes/{number}")));
            }
        }
        Ok(())
    }
}

/// Splits the video into scenes and puts every spoken word into the scene where it begins.
pub fn build(
    host: &dyn Host,
    video: &mut Video,
    transcript: &[Segment],
    least_change: f32,
    shortest_ms: u64,
) -> PackResult<Index> {
    let mut watcher = Watcher::default();
    let count = video.frames.count();
    video.grays(host, |number, gray| {
        watcher.see(gray);
        if number.is_multiple_of(32) {
            host.progress((number * 800 / count) as u32, "scenes");
        }
        Ok(())
    })?;
    let frames = &video.frames;
    let long_enough = |start: u64, now: u64| {
        frames
            .begins_ms(now)
            .saturating_sub(frames.begins_ms(start))
            >= shortest_ms
    };
    let starts = cuts(&watcher.traces, least_change, long_enough);
    let mut scenes: Vec<Scene> = starts
        .iter()
        .enumerate()
        .map(|(place, &start)| {
            let end = starts.get(place + 1).copied().unwrap_or(count);
            let key = shown_best(&watcher.traces, start, end);
            Scene {
                start_frame: start,
                end_frame: end,
                start_pts: frames.pts(start),
                end_pts: frames.pts(end),
                start_ms: frames.begins_ms(start),
                end_ms: frames.begins_ms(end),
                key_frame: key,
                key_pts: frames.pts(key),
                picture: None,
                text: String::new(),
                shows: None,
            }
        })
        .collect();
    for segment in transcript {
        if segment.words.is_empty() {
            say(&mut scenes, segment.start_ms, &segment.text);
        }
        for word in &segment.words {
            say(&mut scenes, word.start_ms, &word.text);
        }
    }
    Ok(Index {
        schema: INDEX_FORMAT.into(),
        source: Source::of(video),
        scenes,
    })
}

fn say(scenes: &mut [Scene], ms: u64, text: &str) {
    let place = scenes.partition_point(|scene| scene.start_ms <= ms);
    if let Some(scene) = scenes.get_mut(place.saturating_sub(1)) {
        if !scene.text.is_empty() && !text.starts_with(char::is_whitespace) {
            scene.text.push(' ');
        }
        scene.text.push_str(if scene.text.is_empty() {
            text.trim_start()
        } else {
            text
        });
    }
}
