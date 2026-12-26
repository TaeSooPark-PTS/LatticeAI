//! Puts all angles on one timeline.

use audio_text_edit::pcm::Pcm;
use lattice_pack_sdk::{Host, PackResult};
use serde::Deserialize;

use crate::correlate::{locate, Line, Match, RATE};
use crate::timecode::{apart, Rate, Timecode};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    /// Sound first, timecode where sound does not help.
    #[default]
    Auto,
    Audio,
    Timecode,
}

/// One camera or recorder.
#[derive(Debug)]
pub struct Angle {
    pub name: String,
    /// Sound at 8 kHz in one channel.
    pub sound: Option<Pcm>,
    pub sound_start: f64,
    pub seconds: f64,
    pub frame_rate: Option<Rate>,
    pub timecode: Option<Timecode>,
    pub day_seconds: Option<f64>,
}

impl Angle {
    fn time_of_day(&self) -> Option<f64> {
        self.timecode.map(Timecode::seconds).or(self.day_seconds)
    }
}

/// How an angle got its place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source {
    Reference,
    Audio(Match),
    Timecode,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// Time on the timeline over time in the file.
    pub line: Line,
    pub source: Source,
    /// How far the timecode is from this place, in seconds.
    pub timecode_error: Option<f64>,
}

/// The angle that the others are compared with: the longest one with sound.
pub fn pick_reference(angles: &[Angle]) -> usize {
    let length = |angle: &Angle| {
        if angle.sound.is_some() {
            angle.seconds
        } else {
            -1.0
        }
    };
    (0..angles.len())
        .rev()
        .max_by(|a, b| length(&angles[*a]).total_cmp(&length(&angles[*b])))
        .unwrap_or(0)
}

/// Finds a place for every angle, or `None` for one that fits nowhere.
///
/// The timeline starts where the first angle starts.
pub fn sync(
    host: &dyn Host,
    angles: &mut [Angle],
    reference: usize,
    method: Method,
) -> PackResult<Vec<Option<Placed>>> {
    let mut placed: Vec<Option<Placed>> = vec![None; angles.len()];
    placed[reference] = Some(Placed {
        line: Line::SAME,
        source: Source::Reference,
        timecode_error: None,
    });
    if method != Method::Timecode {
        by_sound(host, angles, reference, &mut placed)?;
    }
    if method != Method::Audio {
        by_timecode(angles, reference, &mut placed);
    }
    let start = placed
        .iter()
        .flatten()
        .map(|placed| placed.line.offset)
        .fold(f64::INFINITY, f64::min);
    for placed in placed.iter_mut().flatten() {
        placed.line.offset -= start;
    }
    Ok(placed)
}

fn by_sound(
    host: &dyn Host,
    angles: &mut [Angle],
    reference: usize,
    placed: &mut [Option<Placed>],
) -> PackResult<()> {
    let mut anchors = vec![reference];
    let mut next = 0;
    // WHY: an angle that never overlaps the reference may still overlap one that does.
    while let Some(&anchor) = anchors.get(next) {
        next += 1;
        let Some(mut sound) = angles[anchor].sound.take() else {
            continue;
        };
        for index in 0..angles.len() {
            let angle = &mut angles[index];
            let (None, Some(other)) = (placed[index], angle.sound.as_mut()) else {
                continue;
            };
            let done = placed_count(placed) * 700 / placed.len();
            host.progress(200 + done as u32, &angle.name);
            let Some(found) = locate(host, &mut sound, other)? else {
                continue;
            };
            let from_file = Line {
                offset: -angle.sound_start,
                rate: 1.0,
            };
            let to_anchor = Line {
                offset: angles[anchor].sound_start,
                rate: 1.0,
            };
            let base = placed[anchor].map_or(Line::SAME, |anchor| anchor.line);
            placed[index] = Some(Placed {
                line: from_file.then(found.line).then(to_anchor).then(base),
                source: Source::Audio(found),
                timecode_error: None,
            });
            anchors.push(index);
        }
        angles[anchor].sound = Some(sound);
    }
    Ok(())
}

fn placed_count(placed: &[Option<Placed>]) -> usize {
    placed.iter().flatten().count()
}

fn by_timecode(angles: &[Angle], reference: usize, placed: &mut [Option<Placed>]) {
    let clock = std::iter::once(reference)
        .chain(0..angles.len())
        .find_map(|index| {
            let time = angles[index].time_of_day()?;
            Some((index, time, placed[index]?.line.offset))
        });
    let Some((anchor, time, offset)) = clock else {
        return;
    };
    for (index, angle) in angles.iter().enumerate() {
        let Some(own) = angle.time_of_day() else {
            continue;
        };
        let expected = offset + apart(own, time);
        match &mut placed[index] {
            Some(place) if index != anchor => {
                place.timecode_error = Some(expected - place.line.offset);
            }
            Some(_) => {}
            empty => {
                *empty = Some(Placed {
                    line: Line {
                        offset: expected,
                        rate: 1.0,
                    },
                    source: Source::Timecode,
                    timecode_error: None,
                });
            }
        }
    }
}

/// Mean power of every tenth of a second, in dB.
pub fn loudness_steps(sound: &mut Pcm) -> PackResult<Vec<f32>> {
    let step = RATE as usize / 10;
    let mut samples = vec![0.0; step];
    let count = sound.frames.div_ceil(step as u64);
    let mut steps = Vec::with_capacity(count as usize);
    for index in 0..count {
        sound.read((index * step as u64) as i64, &mut samples)?;
        let power = samples.iter().map(|sample| sample * sample).sum::<f32>() / step as f32;
        steps.push(10.0 * power.max(1e-10).log10());
    }
    Ok(steps)
}
