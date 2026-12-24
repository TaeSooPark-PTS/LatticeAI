//! Turns changes in the transcript into an edit decision list.

use lattice_pack_sdk::{Host, PackError, PackResult};
use serde::{Deserialize, Serialize};

use crate::edl::{Clip, Edl, EdlSource, EDL_FORMAT};
use crate::pcm::Pcm;
use crate::text::kept_units;
use crate::transcript::{frame_at, ms_at, rebuild, units, Segment, Unit};
use crate::work::checkpoint;

/// What the numbers of an edit count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// Words of the whole transcript, from 0. A segment without words counts as one.
    #[default]
    Word,
    /// Segments, from 0.
    Segment,
}

/// One change. Numbers always mean places in the original transcript, whatever happened before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    /// Drops everything from `from` to `to`, both included.
    Delete {
        #[serde(default)]
        by: By,
        from: usize,
        to: usize,
    },
    /// Takes `from` to `to` and puts it before `before`, or at the end.
    Move {
        #[serde(default)]
        by: By,
        from: usize,
        to: usize,
        #[serde(default)]
        before: Option<usize>,
    },
    /// Keeps only this text. It is the transcript with words deleted.
    KeepText { text: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub crossfade_ms: u64,
    /// Longest pause that stays on each side of a cut.
    pub pause_ms: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            crossfade_ms: 10,
            pause_ms: 200,
        }
    }
}

/// An edit that is ready to render.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub edl: Edl,
    /// What is heard afterwards, with the new times.
    pub transcript: Vec<Segment>,
    pub source_ms: u64,
    pub duration_ms: u64,
    /// Places in the result where two parts of the recording meet.
    pub cuts_ms: Vec<u64>,
}

/// Plans the edits. It listens to the recording to find a quiet place for every cut.
pub fn plan(
    host: &dyn Host,
    source: EdlSource,
    pcm: &mut Pcm,
    transcript: &[Segment],
    edits: &[Edit],
    options: Options,
) -> PackResult<Plan> {
    let units = units(transcript, pcm.rate, pcm.frames)?;
    let order = apply(&units, transcript.len(), edits)?;
    let mut clips: Vec<Clip> = Vec::new();
    let mut placed = Vec::with_capacity(order.len());
    let mut elapsed = 0;
    let runs = runs(&order);
    for (index, run) in runs.iter().enumerate() {
        checkpoint(host)?;
        let (Some(&first), Some(&last)) = (run.first(), run.last()) else {
            continue;
        };
        let start = if index == 0 && first == 0 {
            0
        } else {
            cut_before(pcm, &units, first, options.pause_ms)?
        };
        let end = if index + 1 == runs.len() && last + 1 == units.len() {
            pcm.frames
        } else {
            cut_after(pcm, &units, last, options.pause_ms)?
        };
        let end = end.max(start + 1).min(pcm.frames);
        let start = start.min(end - 1);
        for &number in *run {
            let time = |frame: u64| ms_at(elapsed + frame.clamp(start, end) - start, pcm.rate);
            placed.push((number, time(units[number].start), time(units[number].end)));
        }
        elapsed += end - start;
        clips.push(Clip { start, end });
    }
    let mut cuts_ms = Vec::new();
    let mut at = 0;
    for clip in clips.iter().take(clips.len().saturating_sub(1)) {
        at += clip.frames();
        cuts_ms.push(ms_at(at, pcm.rate));
    }
    let edl = Edl {
        schema: EDL_FORMAT.into(),
        crossfade: frame_at(options.crossfade_ms, pcm.rate),
        source,
        clips,
    };
    Ok(Plan {
        transcript: rebuild(&units, &placed),
        source_ms: ms_at(pcm.frames, pcm.rate),
        duration_ms: ms_at(edl.frames(), pcm.rate),
        cuts_ms,
        edl,
    })
}

/// Order of the units after all edits.
fn apply(units: &[Unit], segments: usize, edits: &[Edit]) -> PackResult<Vec<usize>> {
    let mut order: Vec<usize> = (0..units.len()).collect();
    for (index, edit) in edits.iter().enumerate() {
        let problem = |field: &str, message: String| {
            PackError::invalid(message).at(format!("/edits/{index}{field}"))
        };
        let select = |by: By, from: usize, to: usize| -> PackResult<(usize, usize)> {
            let count = match by {
                By::Word => units.len(),
                By::Segment => segments,
            };
            if from > to || to >= count {
                return Err(problem("", format!("must lie between 0 and {}", count - 1)));
            }
            Ok(match by {
                By::Word => (from, to + 1),
                By::Segment => (
                    units.partition_point(|unit| unit.segment < from),
                    units.partition_point(|unit| unit.segment <= to),
                ),
            })
        };
        match edit {
            Edit::Delete { by, from, to } => {
                let (from, to) = select(*by, *from, *to)?;
                order.retain(|unit| !(from..to).contains(unit));
            }
            Edit::Move {
                by,
                from,
                to,
                before,
            } => {
                let (from, to) = select(*by, *from, *to)?;
                let target = match before {
                    Some(before) => Some(select(*by, *before, *before)?.0),
                    None => None,
                };
                let (taken, mut rest): (Vec<usize>, Vec<usize>) =
                    order.iter().partition(|unit| (from..to).contains(*unit));
                let place = match target {
                    None => rest.len(),
                    Some(target) => {
                        rest.iter()
                            .position(|unit| *unit == target)
                            .ok_or_else(|| {
                                problem("/before", "is deleted, or part of what moves".into())
                            })?
                    }
                };
                rest.splice(place..place, taken);
                order = rest;
            }
            Edit::KeepText { text } => {
                order = kept_units(units, &order, text)
                    .map_err(|error| error.at(format!("/edits/{index}/text")))?;
            }
        }
    }
    if order.is_empty() {
        return Err(PackError::invalid("nothing is left after these edits").at("/edits"));
    }
    Ok(order)
}

/// Splits an order where the next unit does not follow in the recording.
fn runs(order: &[usize]) -> Vec<&[usize]> {
    order.chunk_by(|a, b| a + 1 == *b).collect()
}

fn cut_before(pcm: &mut Pcm, units: &[Unit], unit: usize, pause_ms: u64) -> PackResult<u64> {
    let border = units[unit].start;
    let earliest = unit.checked_sub(1).map_or(0, |before| units[before].end);
    let from = earliest.max(border.saturating_sub(frame_at(pause_ms, pcm.rate)));
    quiet_place(pcm, from, border)
}

fn cut_after(pcm: &mut Pcm, units: &[Unit], unit: usize, pause_ms: u64) -> PackResult<u64> {
    let border = units[unit].end;
    let latest = units.get(unit + 1).map_or(pcm.frames, |after| after.start);
    let to = latest.min(border + frame_at(pause_ms, pcm.rate));
    quiet_place(pcm, border, to)
}

/// The quietest place between two frames, moved to where the wave crosses zero upwards.
///
/// Words often touch. Then it looks a little to both sides of the border.
fn quiet_place(pcm: &mut Pcm, from: u64, to: u64) -> PackResult<u64> {
    let ms = |ms: u64| frame_at(ms, pcm.rate);
    let (window, reach) = (ms(5).max(4), ms(15));
    let (from, to) = if to - from < 2 * window {
        let middle = from + (to - from) / 2;
        (
            middle.saturating_sub(reach),
            (middle + reach).min(pcm.frames),
        )
    } else {
        (from, to)
    };
    let first = from as i64 - window as i64;
    let count = (to - from + 2 * window) as usize;
    let mut samples = vec![0.0; count * pcm.channels];
    pcm.read(first, &mut samples)?;
    let mono: Vec<f64> = samples
        .chunks_exact(pcm.channels)
        .map(|frame| frame.iter().map(|sample| f64::from(*sample)).sum())
        .collect();
    let mut sums = Vec::with_capacity(count + 1);
    let mut sum = 0.0;
    sums.push(sum);
    for sample in &mono {
        sum += sample * sample;
        sums.push(sum);
    }
    let window = window as usize;
    let half = window / 2;
    let energy = |at: usize| (sums[at + half] - sums[at - half]).max(0.0);
    let places = window..=window + (to - from) as usize;
    let centre = window + (to - from) as usize / 2;
    let quietest = places.clone().map(energy).fold(f64::INFINITY, f64::min);
    let place = places
        .clone()
        .filter(|&at| energy(at) <= quietest + 1e-9)
        .min_by_key(|&at| at.abs_diff(centre))
        .unwrap_or(centre);
    let crossing = |at: usize| mono[at - 1] <= 0.0 && mono[at] > 0.0;
    let place = (0..=window)
        .flat_map(|step| [place.checked_sub(step), Some(place + step)])
        .flatten()
        .find(|at| places.contains(at) && *at < count && crossing(*at))
        .unwrap_or(place);
    Ok(((first + place as i64).max(0) as u64).min(pcm.frames))
}
