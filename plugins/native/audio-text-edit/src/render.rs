//! Plays an edit decision list.
//!
//! Every clip keeps its full length. A crossfade is centred on the cut, and both sides reach a
//! little past it into the recording. Outside the crossfades the samples are those of the
//! recording, bit for bit.

use std::f64::consts::PI;

use lattice_pack_sdk::{Host, PackResult};

use crate::edl::{Clip, Edl};
use crate::pcm::{Pcm, BLOCK};
use crate::work::checkpoint;

/// Where two clips meet: `half` frames before the cut and `half` after it are blended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Join {
    half: u64,
}

/// Plays the list and hands the sound to `sink` in blocks.
pub fn render(
    host: &dyn Host,
    edl: &Edl,
    source: &mut Pcm,
    mut sink: impl FnMut(&[f32]) -> PackResult<()>,
) -> PackResult<()> {
    let clips = merged(&edl.clips);
    let total: u64 = clips.iter().map(Clip::frames).sum();
    let half = edl.crossfade / 2;
    let joins: Vec<Join> = clips
        .windows(2)
        .map(|pair| Join {
            half: half.min(pair[0].frames() / 2).min(pair[1].frames() / 2),
        })
        .collect();
    let (Some(first), Some(last)) = (clips.first(), clips.last()) else {
        return Ok(());
    };
    let opening = if first.start == 0 {
        0
    } else {
        half.min(first.frames() / 2)
    };
    let closing = if last.end >= source.frames {
        0
    } else {
        half.min(last.frames() / 2)
    };
    let channels = source.channels;
    let mut block = vec![0.0; BLOCK * channels];
    let mut done = 0;
    for (index, clip) in clips.iter().enumerate() {
        let lead = index.checked_sub(1).map_or(0, |before| joins[before].half);
        let tail = joins.get(index).map_or(0, |join| join.half);
        let mut at = clip.start + lead;
        while at < clip.end - tail {
            checkpoint(host)?;
            let count = (clip.end - tail - at).min(BLOCK as u64);
            let part = &mut block[..count as usize * channels];
            source.read(at as i64, part)?;
            if index == 0 && at - clip.start < opening {
                for (frame, samples) in part.chunks_exact_mut(channels).enumerate() {
                    let position = at - clip.start + frame as u64;
                    if position < opening {
                        let gain = rise(position, opening);
                        samples.iter_mut().for_each(|sample| *sample *= gain);
                    }
                }
            }
            if index + 1 == clips.len() && clip.end - (at + count) < closing {
                for (frame, samples) in part.chunks_exact_mut(channels).enumerate() {
                    let left = clip.end - (at + frame as u64) - 1;
                    if left < closing {
                        let gain = rise(left, closing);
                        samples.iter_mut().for_each(|sample| *sample *= gain);
                    }
                }
            }
            sink(part)?;
            at += count;
        }
        if let (Some(join), Some(next)) = (joins.get(index), clips.get(index + 1)) {
            sink(&blend(source, clip.end, next.start, join.half)?)?;
        }
        done += clip.frames();
        host.progress((done * 1_000 / total.max(1)) as u32, "render");
    }
    Ok(())
}

fn blend(source: &mut Pcm, cut_out: u64, cut_in: u64, half: u64) -> PackResult<Vec<f32>> {
    let channels = source.channels;
    let length = 2 * half;
    let mut before = vec![0.0; length as usize * channels];
    let mut after = before.clone();
    source.read(cut_out as i64 - half as i64, &mut before)?;
    source.read(cut_in as i64 - half as i64, &mut after)?;
    for (frame, (old, new)) in before
        .chunks_exact_mut(channels)
        .zip(after.chunks_exact(channels))
        .enumerate()
    {
        let gain = rise(frame as u64, length);
        for (old, new) in old.iter_mut().zip(new) {
            *old += (new - *old) * gain;
        }
    }
    Ok(before)
}

/// Raised cosine from 0 to 1. Its slope is flat at both ends, so the blend has no corner.
fn rise(position: u64, length: u64) -> f32 {
    (0.5 - 0.5 * (PI * (position as f64 + 0.5) / length as f64).cos()) as f32
}

/// Clips that continue each other in the recording become one, so nothing is blended there.
fn merged(clips: &[Clip]) -> Vec<Clip> {
    let mut merged: Vec<Clip> = Vec::with_capacity(clips.len());
    for clip in clips {
        match merged.last_mut() {
            Some(last) if last.end == clip.start => last.end = clip.end,
            _ => merged.push(*clip),
        }
    }
    merged
}
