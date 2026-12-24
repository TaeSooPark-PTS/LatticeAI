//! Writes the edited video as a new file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use audio_text_edit::pcm::Pcm;
use audio_text_edit::render::render as render_sound;
use audio_text_edit::wav::{SampleFormat, WavWriter};
use audio_text_edit::work::{checkpoint, failed, Scratch};
use lattice_pack_sdk::{Content, ErrorCode, Host, OutputFile, PackError, PackResult};

use crate::coded::{Coded, Style};
use crate::timeline::Timeline;
use crate::tools::Args;
use crate::video::{Kind, Video};

const DRAFT_WIDTH: usize = 640;

/// Encoders in the order they are tried. All of them keep the frames in the order they are shown.
const ENCODERS: [&[&str]; 5] = [
    &[
        "-c:v", "libx264", "-preset", "veryfast", "-crf", "18", "-bf", "0",
    ],
    &["-c:v", "h264_videotoolbox", "-q:v", "65", "-bf", "0"],
    &[
        "-c:v",
        "h264_mf",
        "-rate_control",
        "quality",
        "-quality",
        "80",
        "-bf",
        "0",
    ],
    &["-c:v", "libopenh264", "-b:v", "12M"],
    &["-c:v", "mpeg4", "-q:v", "3", "-bf", "0"],
];

/// What was written.
pub struct Rendered {
    pub files: Vec<OutputFile>,
    pub frames: u64,
    pub duration_ms: u64,
    pub encoder: &'static str,
}

/// Renders the timeline. The result is refused unless it has exactly the planned frames.
pub fn render(
    host: &dyn Host,
    video: &mut Video,
    sound: Option<Pcm>,
    timeline: &Timeline,
    draft: bool,
) -> PackResult<Rendered> {
    let wav = match sound {
        Some(mut pcm) => {
            let list = timeline.sound(&video.frames, &pcm);
            let mut wav = WavWriter::create(pcm.channels, pcm.rate, SampleFormat::Pcm16)?;
            render_sound(host, &list, &mut pcm, |samples| wav.write(samples))?;
            Some(wav.finish("edited.wav")?)
        }
        None => None,
    };
    let frames: u64 = timeline
        .clips
        .iter()
        .map(crate::timeline::Clip::frames)
        .sum();
    let duration_us: i64 = timeline
        .clips
        .iter()
        .map(|clip| {
            video.frames.begins_us(clip.end_frame) - video.frames.begins_us(clip.start_frame)
        })
        .sum();
    let duration_ms = u64::try_from((duration_us + 500) / 1_000).unwrap_or(0);
    if matches!(video.kind, Kind::Plain(_)) {
        let mut files = vec![plain(host, video, timeline, frames)?];
        files.extend(wav);
        return Ok(Rendered {
            files,
            frames,
            duration_ms,
            encoder: "none",
        });
    }
    let (file, encoder) = coded(host, video, timeline, wav.as_ref(), draft)?;
    Ok(Rendered {
        files: vec![file],
        frames,
        duration_ms,
        encoder,
    })
}

fn plain(
    host: &dyn Host,
    video: &mut Video,
    timeline: &Timeline,
    total: u64,
) -> PackResult<OutputFile> {
    let Kind::Plain(source) = &mut video.kind else {
        return Err(PackError::internal("not a plain video"));
    };
    let (scratch, file) = Scratch::create("y4m")?;
    let mut out = BufWriter::with_capacity(1 << 20, file);
    let mut done = 0;
    writeln!(out, "{}", source.header).map_err(|error| failed(&error))?;
    for number in timeline
        .clips
        .iter()
        .flat_map(|clip| clip.start_frame..clip.end_frame)
    {
        checkpoint(host)?;
        let raw = source.stored(number)?;
        out.write_all(b"FRAME\n")
            .and_then(|()| out.write_all(&raw))
            .map_err(|error| failed(&error))?;
        done += 1;
        host.progress((done * 1_000 / total) as u32, "render");
    }
    out.flush().map_err(|error| failed(&error))?;
    drop(out);
    scratch.deliver("edited.y4m", "video/x-yuv4mpeg")
}

fn absolute(path: &Path) -> PackResult<PathBuf> {
    path.canonicalize().map_err(|error| failed(&error))
}

/// A sound that is a file already, or becomes one.
fn on_disk(file: &OutputFile) -> PackResult<(PathBuf, Option<Scratch>)> {
    match &file.content {
        Content::File(path) => Ok((absolute(Path::new(path))?, None)),
        Content::Inline(bytes) => {
            let (scratch, mut out) = Scratch::create("wav")?;
            out.write_all(&bytes.0).map_err(|error| failed(&error))?;
            Ok((absolute(scratch.path())?, Some(scratch)))
        }
    }
}

fn coded(
    host: &dyn Host,
    video: &Video,
    timeline: &Timeline,
    wav: Option<&OutputFile>,
    draft: bool,
) -> PackResult<(OutputFile, &'static str)> {
    let Kind::Coded(source) = &video.kind else {
        return Err(PackError::internal("not a compressed video"));
    };
    let most = if draft { DRAFT_WIDTH } else { video.width };
    let mut encoder: Option<&'static [&'static str]> = None;
    let mut parts: Vec<Scratch> = Vec::with_capacity(timeline.clips.len());
    for (number, clip) in timeline.clips.iter().enumerate() {
        let (part, _) = Scratch::create("mov")?;
        let target = absolute(part.path())?;
        let range = clip.start_frame..clip.end_frame;
        let tried: &[&'static [&'static str]] = match &encoder {
            Some(known) => std::slice::from_ref(known),
            None => &ENCODERS,
        };
        let mut last = None;
        for words in tried {
            let done = source.cut(
                host,
                video.path(),
                &video.frames,
                &range,
                Style {
                    encoder: words,
                    most,
                },
                &target,
            );
            match done {
                Ok(()) => {
                    encoder = Some(words);
                    last = None;
                    break;
                }
                Err(error) if error.code == ErrorCode::Unsupported => last = Some(error),
                Err(error) => return Err(error),
            }
        }
        if let Some(error) = last {
            return Err(error);
        }
        parts.push(part);
        host.progress(((number + 1) * 900 / timeline.clips.len()) as u32, "render");
    }
    let sound = wav.map(on_disk).transpose()?;
    let (result, _) = Scratch::create("mp4")?;
    join(
        host,
        source,
        video,
        timeline,
        &parts,
        sound.as_ref().map(|s| s.0.as_path()),
        &result,
    )?;
    verify(host, video, timeline, &result)?;
    if let Some(OutputFile {
        content: Content::File(path),
        ..
    }) = wav
    {
        drop(std::fs::remove_file(path));
    }
    let name = encoder
        .and_then(|words| words.get(1))
        .copied()
        .unwrap_or("none");
    Ok((result.deliver("edited.mp4", "video/mp4")?, name))
}

/// Puts the parts and the sound into one file without encoding the picture again.
fn join(
    host: &dyn Host,
    source: &Coded,
    video: &Video,
    timeline: &Timeline,
    parts: &[Scratch],
    sound: Option<&Path>,
    result: &Scratch,
) -> PackResult<()> {
    let (list, mut file): (Scratch, File) = Scratch::create("txt")?;
    let mut text = String::from("ffconcat version 1.0\n");
    for (part, clip) in parts.iter().zip(&timeline.clips) {
        use std::fmt::Write;
        let us = video.frames.begins_us(clip.end_frame) - video.frames.begins_us(clip.start_frame);
        writeln!(
            text,
            "file {}\nduration {}.{:06}",
            part.path().display(),
            us / 1_000_000,
            us % 1_000_000
        )
        .map_err(|error| PackError::internal(error.to_string()))?;
    }
    file.write_all(text.as_bytes())
        .map_err(|error| failed(&error))?;
    let place = absolute(list.path())?;
    let mut args = Args::of(&["-nostdin", "-hide_banner", "-v", "error", "-y"])
        .and(&[
            "-protocol_whitelist",
            "file",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ])
        .path(&place);
    if let Some(sound) = sound {
        args = args.and(&["-protocol_whitelist", "file", "-i"]).path(sound);
        args = args.and(&[
            "-map", "0:v:0", "-map", "1:a:0", "-c:a", "aac", "-b:a", "192k",
        ]);
    } else {
        args = args.and(&["-map", "0:v:0"]);
    }
    let args = args
        .and(&["-c:v", "copy", "-movflags", "+faststart"])
        .and(&["-video_track_timescale", &video.frames.tick.den.to_string()])
        .and(&["-f", "mp4"])
        .path(&absolute(result.path())?);
    source.tools.convert(host, args, &place).map(|_| ())
}

/// Reads the result again: as many frames as planned, each at its planned time.
fn verify(host: &dyn Host, video: &Video, timeline: &Timeline, result: &Scratch) -> PackResult<()> {
    let (_, written) = Coded::open(host, &absolute(result.path())?)?;
    let mut elapsed = 0;
    let mut number = 0;
    let allowed =
        1 + 1_000_000 * i64::from(video.frames.tick.num) / i64::from(video.frames.tick.den);
    for clip in &timeline.clips {
        let from = video.frames.begins_us(clip.start_frame);
        for frame in clip.start_frame..clip.end_frame {
            let planned = elapsed + video.frames.begins_us(frame) - from;
            if number >= written.count()
                || written.begins_us(number).abs_diff(planned) > allowed.unsigned_abs()
            {
                return Err(PackError::internal(format!(
                    "frame {number} of the result is not where it should be"
                )));
            }
            number += 1;
        }
        elapsed += video.frames.begins_us(clip.end_frame) - from;
    }
    if number != written.count() {
        return Err(PackError::internal(format!(
            "the result has {} frames and {number} were planned",
            written.count()
        )));
    }
    Ok(())
}
