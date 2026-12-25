//! Uncompressed Y4M video, read without any other program.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};

use audio_text_edit::work::checkpoint;

use crate::clock::{Frames, Tick};
use crate::picture::{Picture, MAX_SIDE};

const MAGIC: &[u8] = b"YUV4MPEG2 ";
const MAX_LINE: u64 = 1_024;
const MAX_FRAMES: usize = 10_000_000;

/// A Y4M file with the place of every frame.
pub struct Y4m {
    file: File,
    /// First line of the file, for copies of it.
    pub header: String,
    pub width: usize,
    pub height: usize,
    across: usize,
    down: usize,
    bits: u32,
    full_range: bool,
    places: Vec<u64>,
}

fn bad(message: impl std::fmt::Display) -> PackError {
    PackError::invalid(format!("Y4M: {message}"))
}

fn line(input: &mut impl BufRead) -> PackResult<Option<String>> {
    let mut line = Vec::new();
    input
        .take(MAX_LINE)
        .read_until(b'\n', &mut line)
        .map_err(bad)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.pop() != Some(b'\n') {
        return Err(bad("a header does not end"));
    }
    String::from_utf8(line)
        .map(Some)
        .map_err(|_| bad("a header is not text"))
}

/// Tells whether a file is a Y4M video, and goes back to its beginning.
pub fn recognized(file: &mut File) -> PackResult<bool> {
    let mut head = Vec::new();
    file.take(MAGIC.len() as u64)
        .read_to_end(&mut head)
        .map_err(bad)?;
    file.seek(SeekFrom::Start(0)).map_err(bad)?;
    Ok(head == MAGIC)
}

impl Y4m {
    /// Reads the header and finds every frame.
    pub fn open(host: &dyn Host, file: File) -> PackResult<(Self, Frames)> {
        let size = file.metadata().map_err(bad)?.len();
        let mut input = BufReader::new(file);
        let header = line(&mut input)?.ok_or_else(|| bad("the file is empty"))?;
        let (mut width, mut height, mut layout) = (0, 0, "420");
        let (mut full_range, mut tick) = (false, Tick { num: 1, den: 25 });
        for word in header.split(' ').skip(1) {
            let Some((kind, value)) = word.split_at_checked(1) else {
                continue;
            };
            match kind {
                "W" => width = value.parse().unwrap_or(0),
                "H" => height = value.parse().unwrap_or(0),
                "C" => layout = value,
                "F" => {
                    let rate = value.split_once(':').and_then(|(rate, by)| {
                        Some((rate.parse::<u32>().ok()?, by.parse::<u32>().ok()?))
                    });
                    let (den, num) = rate
                        .filter(|(rate, by)| *rate > 0 && *by > 0)
                        .ok_or_else(|| bad("the frame rate is unreadable"))?;
                    tick = Tick { num, den };
                }
                "I" if !matches!(value, "p" | "?") => {
                    return Err(PackError::unsupported("Y4M: interlaced video"));
                }
                "X" if value == "COLORRANGE=FULL" => full_range = true,
                _ => {}
            }
        }
        if width == 0 || height == 0 {
            return Err(bad("the picture is empty"));
        }
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("{width}x{height} is larger than 8K"),
            ));
        }
        let (across, down, bits) = match layout {
            "420" | "420jpeg" | "420mpeg2" | "420paldv" => (2, 2, 8),
            "422" => (2, 1, 8),
            "444" => (1, 1, 8),
            "420p10" => (2, 2, 10),
            "422p10" => (2, 1, 10),
            "444p10" => (1, 1, 10),
            other => return Err(PackError::unsupported(format!("Y4M: layout `{other}`"))),
        };
        let mut video = Self {
            file: input.get_ref().try_clone().map_err(bad)?,
            width,
            height,
            across,
            down,
            bits,
            full_range,
            places: Vec::new(),
            header,
        };
        let length = video.frame_bytes() as u64;
        let mut at = video.header.len() as u64 + 1;
        while at < size {
            if video.places.len().is_multiple_of(4_096) {
                checkpoint(host)?;
            }
            let head = line(&mut input)?.unwrap_or_default();
            if head != "FRAME" && !head.starts_with("FRAME ") {
                return Err(bad("a frame does not begin where it should"));
            }
            let place = at + head.len() as u64 + 1;
            at = place + length;
            if at > size {
                return Err(bad("the last frame is cut off"));
            }
            if video.places.len() >= MAX_FRAMES {
                return Err(PackError::new(ErrorCode::LimitExceeded, "too many frames"));
            }
            video.places.push(place);
            input
                .seek_relative(i64::try_from(length).unwrap_or(i64::MAX))
                .map_err(bad)?;
        }
        let pts = (0..video.places.len() as i64).collect();
        let frames = Frames::new(tick, pts, 1, 0)?;
        Ok((video, frames))
    }

    fn chroma(&self) -> (usize, usize) {
        (
            self.width.div_ceil(self.across),
            self.height.div_ceil(self.down),
        )
    }

    fn deep(&self) -> usize {
        if self.bits > 8 {
            2
        } else {
            1
        }
    }

    pub fn frame_bytes(&self) -> usize {
        let (width, height) = self.chroma();
        (self.width * self.height + 2 * width * height) * self.deep()
    }

    /// Stored bytes of one frame.
    pub fn stored(&mut self, number: u64) -> PackResult<Vec<u8>> {
        let place = usize::try_from(number)
            .ok()
            .and_then(|number| self.places.get(number))
            .copied()
            .ok_or_else(|| bad("the video has fewer frames"))?;
        let mut raw = vec![0; self.frame_bytes()];
        self.file
            .seek(SeekFrom::Start(place))
            .and_then(|_| self.file.read_exact(&mut raw))
            .map_err(bad)?;
        Ok(raw)
    }

    /// Brightness of one frame, eight bits per pixel.
    pub fn gray(&mut self, number: u64) -> PackResult<Vec<u8>> {
        let raw = self.stored(number)?;
        let pixels = self.width * self.height;
        Ok((0..pixels).map(|place| self.sample(&raw, place)).collect())
    }

    fn sample(&self, raw: &[u8], place: usize) -> u8 {
        if self.bits > 8 {
            let value = u16::from_le_bytes([raw[2 * place], raw[2 * place + 1]]);
            (value >> (self.bits - 8)).min(255) as u8
        } else {
            raw[place]
        }
    }

    /// One frame in color. Large pictures are mixed as BT.709 says, small ones as BT.601.
    pub fn picture(&mut self, number: u64) -> PackResult<Picture> {
        let raw = self.stored(number)?;
        let (red, blue) = if self.height >= 720 {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let (black, luma, swing) = if self.full_range {
            (0.0, 255.0, 255.0)
        } else {
            (16.0, 219.0, 224.0)
        };
        let (width, height) = self.chroma();
        let first_blue = self.width * self.height;
        let first_red = first_blue + width * height;
        let value = |place: usize| f64::from(self.sample(&raw, place));
        let mut data = Vec::with_capacity(first_blue * 3);
        for y in 0..self.height {
            for x in 0..self.width {
                let light = (value(y * self.width + x) - black) / luma;
                let place = y / self.down * width + x / self.across;
                let cb = (value(first_blue + place) - 128.0) / swing;
                let cr = (value(first_red + place) - 128.0) / swing;
                let r = light + 2.0 * (1.0 - red) * cr;
                let b = light + 2.0 * (1.0 - blue) * cb;
                let g = (light - red * r - blue * b) / (1.0 - red - blue);
                data.extend([r, g, b].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
            }
        }
        Ok(Picture {
            width: self.width,
            height: self.height,
            data,
        })
    }
}
