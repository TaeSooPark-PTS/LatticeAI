//! Compressed video, decoded by FFmpeg with the graphics processor first.

use std::ops::Range;
use std::path::Path;

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use serde::Deserialize;

use crate::clock::{Frames, Tick};
use crate::picture::{fitted, Picture, MAX_SIDE, SMALL};
use crate::tools::{Args, Check, Tools};

/// Decoders on the graphics processor: name, and the format its pictures have there.
const HARDWARE: &[(&str, &str)] = if cfg!(target_os = "macos") {
    &[("videotoolbox", "videotoolbox_vld")]
} else if cfg!(windows) {
    &[("d3d11va", "d3d11")]
} else {
    &[("vaapi", "vaapi"), ("cuda", "cuda")]
};

/// Brings a picture back from the graphics processor.
const DOWNLOAD: &str = "hwdownload,format=nv12|p010le|nv16|p210le|nv24|p410le,";

const MAX_FRAMES: usize = 10_000_000;

#[derive(Deserialize)]
struct Described {
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    packets: Vec<Stamp>,
    #[serde(default)]
    frames: Vec<Stamp>,
    #[serde(default)]
    format: Container,
}

#[derive(Default, Deserialize)]
struct Container {
    #[serde(default)]
    start_time: Option<String>,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: String,
    #[serde(default)]
    codec_name: Option<String>,
    #[serde(default)]
    width: usize,
    #[serde(default)]
    height: usize,
    #[serde(default)]
    time_base: String,
    #[serde(default)]
    field_order: Option<String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
    #[serde(default)]
    disposition: Disposition,
}

#[derive(Default, Deserialize)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize)]
struct SideData {
    #[serde(default)]
    rotation: Option<f64>,
}

#[derive(Deserialize)]
struct Stamp {
    #[serde(default)]
    pts: Option<i64>,
    #[serde(default)]
    duration: Option<i64>,
    #[serde(default)]
    flags: String,
}

/// A compressed video.
#[derive(Debug, Clone)]
pub struct Coded {
    pub tools: Tools,
    /// Decoder of the graphics processor, when one works for this file.
    hardware: Option<(&'static str, &'static str)>,
    pub codec: String,
    /// Size on the screen.
    pub width: usize,
    pub height: usize,
    pub has_sound: bool,
    threads: String,
}

fn stamps(list: &[Stamp]) -> PackResult<(Vec<i64>, i64)> {
    let shown: Vec<&Stamp> = list
        .iter()
        .filter(|stamp| !stamp.flags.contains('D'))
        .collect();
    let mut pts = Vec::with_capacity(shown.len());
    let mut last = (i64::MIN, 0);
    for stamp in shown {
        let at = stamp
            .pts
            .ok_or_else(|| PackError::unsupported("a frame of the video has no time stamp"))?;
        if at > last.0 {
            last = (at, stamp.duration.unwrap_or(0));
        }
        pts.push(at);
    }
    if pts.len() > MAX_FRAMES {
        return Err(PackError::new(ErrorCode::LimitExceeded, "too many frames"));
    }
    Ok((pts, last.1))
}

fn micros(seconds: &str) -> Option<i64> {
    let seconds: f64 = seconds.parse().ok()?;
    seconds
        .is_finite()
        .then_some((seconds * 1e6).round() as i64)
}

/// Filter that lets exactly these frames through, by their time stamps.
fn only(frames: &Frames, range: &Range<u64>) -> String {
    let (start, end) = (frames.pts(range.start), frames.pts(range.end));
    format!("trim=start_pts={start}:end_pts={end},")
}

impl Coded {
    pub fn open(host: &dyn Host, path: &Path) -> PackResult<(Self, Frames)> {
        let tools = Tools::find()?;
        let read = |args: &[&str]| -> PackResult<Described> {
            let base = Args::of(&["-v", "error", "-of", "json", "-protocol_whitelist", "file"]);
            let text = tools.describe(host, base.and(args), path)?;
            serde_json::from_slice(&text)
                .map_err(|error| PackError::invalid(format!("not a readable video: {error}")))
        };
        let about = read(&["-show_streams", "-show_format"])?;
        let video = about
            .streams
            .iter()
            .find(|stream| stream.codec_type == "video" && stream.disposition.attached_pic == 0)
            .ok_or_else(|| PackError::invalid("the file has no video"))?;
        let tick = video
            .time_base
            .split_once('/')
            .and_then(|(num, den)| {
                Some(Tick {
                    num: num.parse().ok()?,
                    den: den.parse().ok()?,
                })
            })
            .ok_or_else(|| PackError::invalid("the video has no clock"))?;
        if video.width == 0 || video.height == 0 {
            return Err(PackError::invalid("the video has no size"));
        }
        if video.width > MAX_SIDE || video.height > MAX_SIDE {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("{}x{} is larger than 8K", video.width, video.height),
            ));
        }
        let turned = video
            .side_data_list
            .iter()
            .filter_map(|data| data.rotation)
            .any(|degrees| {
                (degrees.abs() - 90.0).abs() < 1.0 || (degrees.abs() - 270.0).abs() < 1.0
            });
        let start_us = about
            .format
            .start_time
            .as_deref()
            .and_then(micros)
            .unwrap_or(0);
        // WHY: an interlaced frame may lie in two packets, so only the decoder can count its frames.
        let whole = matches!(
            video.field_order.as_deref(),
            None | Some("progressive" | "unknown")
        );
        let (pts, last) = if whole {
            stamps(
                &read(&[
                    "-select_streams",
                    "V:0",
                    "-show_entries",
                    "packet=pts,duration,flags",
                ])?
                .packets,
            )?
        } else {
            stamps(
                &read(&[
                    "-select_streams",
                    "V:0",
                    "-show_entries",
                    "frame=pts,duration",
                ])?
                .frames,
            )?
        };
        let frames = Frames::new(tick, pts, last, start_us)?;
        let processors = std::thread::available_parallelism().map_or(2, usize::from);
        let mut coded = Self {
            tools: tools.clone(),
            hardware: None,
            codec: video.codec_name.clone().unwrap_or_default(),
            width: if turned { video.height } else { video.width },
            height: if turned { video.width } else { video.height },
            has_sound: about
                .streams
                .iter()
                .any(|stream| stream.codec_type == "audio"),
            threads: (processors / 2).clamp(1, 4).to_string(),
        };
        for hardware in HARDWARE {
            let tried = Self {
                hardware: Some(*hardware),
                ..coded.clone()
            };
            let args = tried
                .input(path, None)
                .and(&["-frames:v", "1", "-vf"])
                .and(&[&tried.filter("scale=64:36,format=gray")])
                .and(&["-f", "null", "-"]);
            match tools.convert(host, args, path) {
                Ok(_) => {
                    coded = tried;
                    break;
                }
                Err(error) if error.code == ErrorCode::Cancelled => return Err(error),
                Err(_) => {}
            }
        }
        Ok((coded, frames))
    }

    /// Name of the decoder in use.
    pub fn decoder(&self) -> &'static str {
        self.hardware.map_or("software", |(name, _)| name)
    }

    fn input(&self, path: &Path, from: Option<&str>) -> Args {
        let mut args = Args::of(&["-nostdin", "-hide_banner", "-v", "error", "-y"]);
        args = args.and(&[
            "-protocol_whitelist",
            "file,pipe",
            "-threads",
            &self.threads,
        ]);
        if let Some((name, format)) = self.hardware {
            args = args.and(&["-hwaccel", name, "-hwaccel_output_format", format]);
        }
        if let Some(from) = from {
            args = args.and(&["-seek_timestamp", "1", "-ss", from]);
        }
        args.and(&["-copyts", "-i"])
            .path(path)
            .and(&["-map", "0:V:0"])
    }

    fn filter(&self, rest: &str) -> String {
        let download = if self.hardware.is_some() {
            DOWNLOAD
        } else {
            ""
        };
        format!("{download}{rest}")
    }

    /// Decodes frames from `from` up to but not including `to`, in order. `each` gets the number of
    /// the frame and its bytes, and answers whether it wants more.
    pub fn decode(
        &self,
        check: Check<'_>,
        path: &Path,
        frames: &Frames,
        range: Range<u64>,
        shape: Shape,
        mut each: impl FnMut(u64, &[u8]) -> PackResult<bool>,
    ) -> PackResult<()> {
        let count = range.end - range.start;
        let (width, height, format, size) = match shape {
            Shape::Gray => (SMALL.0, SMALL.1, "gray", SMALL.0 * SMALL.1),
            Shape::Color(most) => {
                let (width, height) = fitted(self.width, self.height, most);
                (width, height, "rgb24", width * height * 3)
            }
        };
        let args = self
            .input(path, frames.just_before(range.start).as_deref())
            .and(&["-fps_mode", "passthrough", "-vf"])
            .and(&[&self.filter(&format!(
                "{}scale={width}:{height}:flags=area,format={format}",
                only(frames, &range)
            ))])
            .and(&["-f", "rawvideo", "-"]);
        let mut next = range.start;
        let mut wanted = true;
        self.tools.stream(check, args, path, size, |bytes| {
            wanted = each(next, bytes)?;
            next += 1;
            Ok(wanted)
        })?;
        if wanted && next != range.end {
            return Err(PackError::unsupported(format!(
                "the decoder showed {} of {count} frames, so their numbers are not certain",
                next - range.start
            )));
        }
        Ok(())
    }

    /// Writes frames as a file of its own, without sound. Its first frame has the time stamp 0.
    pub fn cut(
        &self,
        host: &dyn Host,
        path: &Path,
        frames: &Frames,
        range: &Range<u64>,
        style: Style<'_>,
        target: &Path,
    ) -> PackResult<()> {
        let (width, height) = fitted(self.width, self.height, style.most);
        let (width, height) = ((width / 2 * 2).max(2), (height / 2 * 2).max(2));
        let filter = self.filter(&format!(
            "{}setpts=PTS-STARTPTS,scale={width}:{height},format=yuv420p",
            only(frames, range)
        ));
        let tick = frames.tick;
        let args = self
            .input(path, frames.just_before(range.start).as_deref())
            .and(&["-an", "-fps_mode", "passthrough", "-vf", &filter])
            .and(&["-enc_time_base", &format!("{}/{}", tick.num, tick.den)])
            .and(style.encoder)
            .and(&["-video_track_timescale", &tick.den.to_string()])
            .and(&["-f", "mov"])
            .path(target);
        self.tools.convert(host, args, path).map(|_| ())
    }

    /// Time stamp of the first frame that the decoder shows when it is asked for `number`, or for
    /// everything from the beginning until that frame.
    fn stamp_shown(
        &self,
        host: &dyn Host,
        path: &Path,
        from: Option<&str>,
        select: &str,
        size: (usize, usize),
    ) -> PackResult<(i64, Vec<u8>)> {
        let (width, height) = size;
        let filter = self.filter(&format!(
            "{select}scale={width}:{height}:flags=area,format=rgb24,showinfo"
        ));
        let args = self
            .input(path, from)
            .and(&[
                "-v",
                "info",
                "-nostats",
                "-frames:v",
                "1",
                "-fps_mode",
                "passthrough",
                "-vf",
            ])
            .and(&[&filter, "-f", "rawvideo", "-"]);
        let finished = self.tools.convert(host, args, path)?;
        let notes = String::from_utf8_lossy(&finished.stderr);
        let stamp = notes
            .lines()
            .filter(|line| line.contains("showinfo"))
            .find_map(|line| {
                let rest = line.split_once("pts:")?.1.trim_start();
                rest.split_whitespace().next()?.parse().ok()
            })
            .ok_or_else(|| PackError::unsupported("the decoder showed no frame"))?;
        if finished.stdout.len() != width * height * 3 {
            return Err(PackError::unsupported("the decoder showed no whole frame"));
        }
        Ok((stamp, finished.stdout))
    }

    /// Exactly the frame `number`. The time stamp that the decoder reports has to be the one of the
    /// frame; a quick jump that lands elsewhere is repeated from the beginning.
    pub fn picture(
        &self,
        host: &dyn Host,
        path: &Path,
        frames: &Frames,
        number: u64,
        most: usize,
    ) -> PackResult<Picture> {
        let size = fitted(self.width, self.height, most);
        let wanted = frames.pts(number);
        let quick = self.stamp_shown(host, path, frames.just_before(number).as_deref(), "", size);
        let data = match quick {
            Ok((stamp, data)) if stamp == wanted => data,
            Err(error) if error.code == ErrorCode::Cancelled => return Err(error),
            _ => {
                let select = format!("select=eq(pts\\,{wanted}),");
                let (stamp, data) = self.stamp_shown(host, path, None, &select, size)?;
                if stamp != wanted {
                    return Err(PackError::unsupported("the decoder cannot find this frame"));
                }
                data
            }
        };
        Ok(Picture {
            width: size.0,
            height: size.1,
            data,
        })
    }
}

/// How frames are written.
#[derive(Debug, Clone, Copy)]
pub struct Style<'a> {
    /// Options of FFmpeg that name the encoder and its quality.
    pub encoder: &'a [&'a str],
    /// Largest width.
    pub most: usize,
}

/// How decoded frames are wanted.
#[derive(Debug, Clone, Copy)]
pub enum Shape {
    /// Small gray pictures of the size [`SMALL`].
    Gray,
    /// Color, at most this wide.
    Color(usize),
}
