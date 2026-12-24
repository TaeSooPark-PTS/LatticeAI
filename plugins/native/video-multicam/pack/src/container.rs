//! Reads times from MP4, MOV and Broadcast WAV files, without touching picture or sound.

use std::io::{Read, Seek, SeekFrom};

use crate::timecode::{Rate, Timecode};

const MAX_INDEX_BYTES: u64 = 256 << 20;
/// A damaged file could otherwise look like millions of empty boxes.
const MAX_BOXES: usize = 10_000;
const BEXT_TIME_AT: usize = 338;

/// What a file says about its own times.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FileTimes {
    pub frame_rate: Option<Rate>,
    pub timecode: Option<Timecode>,
    /// Time of day of the first sample, from the `bext` chunk of a field recorder.
    pub day_seconds: Option<f64>,
    /// Where the first decoded sample lies in the time of the file. AAC starts a little before 0.
    pub sound_start: f64,
    pub seconds: Option<f64>,
}

/// Reads what is there. Anything missing or broken stays empty.
pub fn read_times<R: Read + Seek>(file: &mut R) -> FileTimes {
    let mut head = [0_u8; 12];
    if file.seek(SeekFrom::Start(0)).is_err() || file.read_exact(&mut head).is_err() {
        return FileTimes::default();
    }
    if &head[..4] == b"RIFF" && &head[8..] == b"WAVE" {
        read_wav(file).unwrap_or_default()
    } else {
        read_movie(file).unwrap_or_default()
    }
}

fn read_wav<R: Read + Seek>(file: &mut R) -> Option<FileTimes> {
    let mut at = 12;
    let (mut rate, mut samples) = (None, None);
    for _ in 0..MAX_BOXES {
        if rate.is_some() && samples.is_some() {
            break;
        }
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0_u8; 8];
        file.read_exact(&mut head).ok()?;
        let size = u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        match &head[..4] {
            b"bext" => {
                let mut body = [0_u8; BEXT_TIME_AT + 8];
                file.read_exact(&mut body).ok()?;
                let time = body[BEXT_TIME_AT..].first_chunk::<8>()?;
                samples = Some(u64::from_le_bytes(*time));
            }
            b"fmt " => {
                let mut body = [0_u8; 8];
                file.read_exact(&mut body).ok()?;
                rate = Some(u32::from_le_bytes([body[4], body[5], body[6], body[7]]));
            }
            _ => {}
        }
        at += 8 + size + size % 2;
    }
    let (samples, rate) = (samples?, rate.filter(|rate| *rate > 0)?);
    Some(FileTimes {
        day_seconds: (samples > 0).then(|| samples as f64 / f64::from(rate)),
        ..FileTimes::default()
    })
}

/// Header and body of the box at the beginning of `bytes`, and what follows.
fn next_box(bytes: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let size = number(bytes, 0)? as usize;
    let kind = bytes.get(4..8)?;
    let (head, size) = match size {
        0 => (8, bytes.len()),
        1 => (16, usize::try_from(long(bytes, 8)?).ok()?),
        size => (8, size),
    };
    let body = bytes.get(head..size)?;
    Some((kind, body, bytes.get(size..)?))
}

fn children(mut bytes: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let (kind, body, rest) = next_box(bytes)?;
        bytes = rest;
        Some((kind, body))
    })
}

fn find<'a>(bytes: &'a [u8], path: &[&[u8]]) -> Option<&'a [u8]> {
    path.iter().try_fold(bytes, |bytes, wanted| {
        children(bytes)
            .find(|(kind, _)| kind == wanted)
            .map(|(_, body)| body)
    })
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

fn long(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// Time units per second and length, from a `mvhd` or `mdhd` box.
fn scale_and_length(body: &[u8]) -> Option<(f64, f64)> {
    let (scale, length) = if *body.first()? == 1 {
        (number(body, 20)?, long(body, 24)?)
    } else {
        (number(body, 12)?, u64::from(number(body, 16)?))
    };
    (scale > 0).then_some((f64::from(scale), length as f64))
}

/// Seconds between the time of the file and the first stored sample of a track.
fn edit_start(track: &[u8], movie_scale: f64, media_scale: f64) -> f64 {
    let Some(list) = find(track, &[b"edts", b"elst"]) else {
        return 0.0;
    };
    let wide = list.first() == Some(&1);
    let entry = if wide { 20 } else { 12 };
    let mut empty = 0.0;
    for index in 0..number(list, 4).unwrap_or(0).min(64) as usize {
        let at = 8 + index * entry;
        let fields = if wide {
            long(list, at).zip(long(list, at + 8).map(|time| time as i64))
        } else {
            number(list, at)
                .map(u64::from)
                .zip(number(list, at + 4).map(|time| i64::from(time as i32)))
        };
        match fields {
            Some((length, -1)) => empty += length as f64 / movie_scale,
            Some((_, time)) => return empty - time as f64 / media_scale,
            None => break,
        }
    }
    empty
}

fn read_movie<R: Read + Seek>(file: &mut R) -> Option<FileTimes> {
    let index = movie_index(file)?;
    let (movie_scale, length) = scale_and_length(find(&index, &[b"mvhd"])?)?;
    let mut times = FileTimes {
        seconds: Some(length / movie_scale).filter(|seconds| *seconds > 0.0),
        ..FileTimes::default()
    };
    let mut has_sound = false;
    for (_, track) in children(&index).filter(|(kind, _)| *kind == b"trak") {
        let Some(media) = find(track, &[b"mdia"]) else {
            continue;
        };
        let Some((scale, length)) = find(media, &[b"mdhd"]).and_then(scale_and_length) else {
            continue;
        };
        let table = find(media, &[b"minf", b"stbl"]);
        match find(media, &[b"hdlr"]).and_then(|body| body.get(8..12)) {
            Some(b"soun") if !has_sound => {
                has_sound = true;
                times.sound_start = edit_start(track, movie_scale, scale);
            }
            Some(b"vide") if times.frame_rate.is_none() => {
                times.frame_rate = table
                    .and_then(|table| find(table, &[b"stts"]))
                    .and_then(sample_count)
                    .and_then(|count| Rate::near(f64::from(count) * scale / length));
            }
            Some(b"tmcd") if times.timecode.is_none() => {
                times.timecode = table.and_then(|table| read_timecode(file, table));
            }
            _ => {}
        }
    }
    Some(times)
}

fn movie_index<R: Read + Seek>(file: &mut R) -> Option<Vec<u8>> {
    let end = file.seek(SeekFrom::End(0)).ok()?;
    let mut at = 0;
    for _ in 0..MAX_BOXES {
        if at + 8 > end {
            break;
        }
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0_u8; 16];
        file.read_exact(&mut head[..8]).ok()?;
        let (head_size, size) = match number(&head, 0)? {
            0 => (8, end - at),
            1 => {
                file.read_exact(&mut head[8..]).ok()?;
                (16, long(&head, 8)?)
            }
            size => (8, u64::from(size)),
        };
        let body = size.checked_sub(head_size)?;
        if &head[4..8] == b"moov" {
            let mut index = Vec::new();
            file.take(body.min(MAX_INDEX_BYTES))
                .read_to_end(&mut index)
                .ok()?;
            return Some(index);
        }
        at = at.checked_add(size)?;
    }
    None
}

fn sample_count(table: &[u8]) -> Option<u32> {
    let entries = number(table, 4)? as usize;
    (0..entries.min(table.len() / 8))
        .map(|index| number(table, 8 + index * 8))
        .try_fold(0_u32, |sum, count| sum.checked_add(count?))
        .filter(|count| *count > 0)
}

fn read_timecode<R: Read + Seek>(file: &mut R, table: &[u8]) -> Option<Timecode> {
    let (kind, entry, _) = next_box(find(table, &[b"stsd"])?.get(8..)?)?;
    if kind != b"tmcd" {
        return None;
    }
    let flags = number(entry, 12)?;
    let (scale, length) = (number(entry, 16)?, number(entry, 20)?);
    let rate = Rate::near(f64::from(scale) / f64::from(length))?;
    let place = match find(table, &[b"stco"]) {
        Some(places) => u64::from(number(places, 8)?),
        None => long(find(table, &[b"co64"])?, 8)?,
    };
    let mut sample = [0_u8; 4];
    file.seek(SeekFrom::Start(place)).ok()?;
    file.read_exact(&mut sample).ok()?;
    Some(Timecode {
        frame: u64::from(u32::from_be_bytes(sample)),
        rate,
        drop: flags & 1 == 1,
    })
}
