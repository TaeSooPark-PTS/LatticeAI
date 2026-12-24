//! The edit decision list: which parts of the recording are heard, in which order.

use lattice_pack_sdk::{PackError, PackResult};
use serde::{Deserialize, Serialize};

/// Format name of this list.
pub const EDL_FORMAT: &str = "lattice.audio-edl.v1";

const MAX_FADE_MS: u64 = 1_000;

/// The recording that a list belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EdlSource {
    pub name: String,
    pub sha256: String,
    pub sample_rate: u32,
    pub channels: usize,
    pub frames: u64,
}

/// A part of the recording: sample frames from `start` up to but not including `end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub start: u64,
    pub end: u64,
}

impl Clip {
    pub fn frames(&self) -> u64 {
        self.end - self.start
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edl {
    pub schema: String,
    pub source: EdlSource,
    /// Length of the crossfade at every cut, in sample frames.
    pub crossfade: u64,
    pub clips: Vec<Clip>,
}

impl Edl {
    /// Checks a list that came from outside.
    pub fn check(&self) -> PackResult<()> {
        let problem = |field: &str, message: &str| {
            Err(PackError::invalid(message).at(format!("/edl/{field}")))
        };
        if self.schema != EDL_FORMAT {
            return problem("schema", &format!("must be `{EDL_FORMAT}`"));
        }
        if self.source.sample_rate == 0 || self.source.channels == 0 {
            return problem("source", "has no sample rate or no channels");
        }
        if self.crossfade > u64::from(self.source.sample_rate) * MAX_FADE_MS / 1_000 {
            return problem("crossfade", "is longer than one second");
        }
        if self.clips.is_empty() {
            return problem("clips", "is empty");
        }
        for (index, clip) in self.clips.iter().enumerate() {
            if clip.start >= clip.end || clip.end > self.source.frames {
                return problem(&format!("clips/{index}"), "is not a part of the recording");
            }
        }
        Ok(())
    }

    /// Length of the result in sample frames. Crossfades take no time away.
    pub fn frames(&self) -> u64 {
        self.clips.iter().map(Clip::frames).sum()
    }
}
