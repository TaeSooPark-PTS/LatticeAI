//! Finished videos: plain Y4M files, or ProRes with an alpha channel made by FFmpeg.

use std::fs::File;
use std::io::{BufWriter, Write};

use audio_text_edit::work::{failed, Scratch};
use lattice_pack_sdk::{OutputFile, PackError, PackResult};
use video_studio_pack::tools::{Args, Feed, Tools};

use crate::plane::Size;

/// Frames in so many seconds: count, then seconds.
pub type Rate = (u64, u64);

/// What a frame weighs in a plain video.
pub fn frame_bytes((width, height): Size) -> u64 {
    let colors = 2 * width.div_ceil(2) * height.div_ceil(2);
    (6 + width * height + colors) as u64
}

pub struct Plain {
    scratch: Scratch,
    out: BufWriter<File>,
}

impl Plain {
    pub fn create((width, height): Size, rate: Rate) -> PackResult<Self> {
        let (scratch, file) = Scratch::create("y4m")?;
        let mut out = BufWriter::with_capacity(1 << 20, file);
        writeln!(
            out,
            "YUV4MPEG2 W{width} H{height} F{}:{} Ip A1:1 C420jpeg XCOLORRANGE=FULL",
            rate.0, rate.1
        )
        .map_err(|error| failed(&error))?;
        Ok(Self { scratch, out })
    }

    fn frame(&mut self, planes: &[&[u8]]) -> PackResult<()> {
        self.out
            .write_all(b"FRAME\n")
            .map_err(|error| failed(&error))?;
        for plane in planes {
            self.out.write_all(plane).map_err(|error| failed(&error))?;
        }
        Ok(())
    }

    /// One gray frame.
    pub fn gray(&mut self, gray: &[u8], (width, height): Size) -> PackResult<()> {
        let none = vec![128; width.div_ceil(2) * height.div_ceil(2)];
        self.frame(&[gray, &none, &none])
    }

    /// One frame in color, mixed as readers of this kind of file expect it.
    pub fn color(&mut self, rgb: &[u8], (width, height): Size) -> PackResult<()> {
        let (red, blue) = if height >= 720 {
            (0.2126, 0.0722)
        } else {
            (0.299, 0.114)
        };
        let across = width.div_ceil(2);
        let mut luma = Vec::with_capacity(width * height);
        let mut sums = vec![[0.0_f32; 3]; across * height.div_ceil(2)];
        for (at, pixel) in rgb.as_chunks::<3>().0.iter().enumerate() {
            let [r, g, b] = pixel.map(f32::from);
            let light = red * r + (1.0 - red - blue) * g + blue * b;
            luma.push(light.round() as u8);
            let sum = &mut sums[at / width / 2 * across + at % width / 2];
            sum[0] += (b - light) / (2.0 * (1.0 - blue));
            sum[1] += (r - light) / (2.0 * (1.0 - red));
            sum[2] += 1.0;
        }
        let plane = |side: usize| -> Vec<u8> {
            sums.iter()
                .map(|sum| (128.0 + sum[side] / sum[2]).round().clamp(0.0, 255.0) as u8)
                .collect()
        };
        self.frame(&[&luma, &plane(0), &plane(1)])
    }

    pub fn finish(mut self, name: &str) -> PackResult<OutputFile> {
        self.out.flush().map_err(|error| failed(&error))?;
        drop(self.out);
        self.scratch.deliver(name, "video/x-yuv4mpeg")
    }
}

/// A film with an alpha channel.
pub struct Layer {
    scratch: Scratch,
    feed: Feed,
}

impl Layer {
    pub fn create((width, height): Size, rate: Rate) -> PackResult<Self> {
        let (scratch, _) = Scratch::create("mov")?;
        let target = scratch
            .path()
            .canonicalize()
            .map_err(|error| PackError::internal(error.to_string()))?;
        let matrix = if height >= 720 { "bt709" } else { "smpte170m" };
        let filter = format!("scale=out_color_matrix={matrix}:out_range=tv,format=yuva444p10le");
        let args = Args::of(&["-hide_banner", "-v", "error", "-y"])
            .and(&["-protocol_whitelist", "file,pipe"])
            .and(&["-f", "rawvideo", "-pix_fmt", "rgba"])
            .and(&["-s", &format!("{width}x{height}")])
            .and(&["-framerate", &format!("{}/{}", rate.0, rate.1)])
            .and(&["-i", "pipe:0", "-an", "-vf", &filter])
            .and(&[
                "-c:v",
                "prores_ks",
                "-profile:v",
                "4444",
                "-alpha_bits",
                "16",
            ])
            .and(&["-vendor", "apl0", "-colorspace", matrix, "-f", "mov"])
            .path(&target);
        Ok(Self {
            scratch,
            feed: Tools::find()?.feed(args)?,
        })
    }

    pub fn frame(&mut self, rgb: &[u8], shares: &[u8]) -> PackResult<()> {
        let mut data = Vec::with_capacity(shares.len() * 4);
        for ([r, g, b], share) in rgb.as_chunks::<3>().0.iter().zip(shares) {
            data.extend([*r, *g, *b, *share]);
        }
        self.feed.write(&data)
    }

    pub fn finish(self, name: &str) -> PackResult<OutputFile> {
        self.feed.finish()?;
        self.scratch.deliver(name, "video/quicktime")
    }
}
