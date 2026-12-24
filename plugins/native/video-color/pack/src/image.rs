//! Pictures: PNG files and uncompressed Y4M video.

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};

use lattice_pack_sdk::{Blob, ErrorCode, Host, PackError, PackResult, MAX_BLOB_READ};

use crate::color::{Rgb, Space};

const MAX_SIDE: usize = 8_192;
const MAX_PIXELS: usize = 8_192 * 4_320;
const MAX_HEADER: u64 = 1_024;

/// One picture. Its values are code values from 0 to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<Rgb>,
    pub alpha: Option<Vec<u16>>,
    /// Whether 8 bits per value are not enough.
    pub deep: bool,
}

/// Reads the bytes of a blob in order.
pub struct BlobReader<'a> {
    host: &'a dyn Host,
    blob: &'a Blob,
    offset: u64,
    part: std::io::Cursor<Vec<u8>>,
    /// The application may offer the file itself, which is quicker.
    file: Option<File>,
}

impl<'a> BlobReader<'a> {
    pub fn new(host: &'a dyn Host, blob: &'a Blob) -> PackResult<Self> {
        let file = blob.path.as_ref().map(File::open).transpose();
        Ok(Self {
            host,
            blob,
            offset: 0,
            part: std::io::Cursor::default(),
            file: file.map_err(|error| PackError::internal(format!("`{}`: {error}", blob.name)))?,
        })
    }
}

impl Read for BlobReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if let Some(file) = &mut self.file {
            return file.read(out);
        }
        if self.part.position() == self.part.get_ref().len() as u64 && self.offset < self.blob.size
        {
            let part = self
                .host
                .blob_read(self.blob.id, self.offset, MAX_BLOB_READ)
                .map_err(|error| std::io::Error::other(error.message))?;
            self.offset += part.len() as u64;
            self.part = std::io::Cursor::new(part);
        }
        self.part.read(out)
    }
}

fn check_size(width: usize, height: usize) -> PackResult<()> {
    if width == 0 || height == 0 {
        return Err(PackError::invalid("the picture is empty"));
    }
    if width > MAX_SIDE || height > MAX_SIDE || width * height > MAX_PIXELS {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!("{width}x{height} is larger than 8K"),
        ));
    }
    Ok(())
}

/// Reads a PNG file with 8 or 16 bits.
pub fn read_png(bytes: &[u8]) -> PackResult<Picture> {
    let bad = |error: png::DecodingError| PackError::invalid(format!("PNG: {error}"));
    let limits = png::Limits { bytes: 1 << 30 };
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), limits);
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(bad)?;
    let (width, height) = (reader.info().width as usize, reader.info().height as usize);
    check_size(width, height)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| PackError::invalid("PNG: too large"))?;
    let mut data = vec![0; size];
    let info = reader.next_frame(&mut data).map_err(bad)?;
    let deep = info.bit_depth == png::BitDepth::Sixteen;
    let values: Vec<u16> = if deep {
        data.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes(*pair))
            .collect()
    } else {
        data.iter().map(|value| u16::from(*value) * 257).collect()
    };
    let channels = info.color_type.samples();
    let light = |value: u16| f32::from(value) / 65_535.0;
    let colored = channels >= 3;
    let pixels = values
        .chunks_exact(channels)
        .map(|pixel| {
            if colored {
                [light(pixel[0]), light(pixel[1]), light(pixel[2])]
            } else {
                [light(pixel[0]); 3]
            }
        })
        .collect();
    let alpha = matches!(channels, 2 | 4).then(|| {
        values
            .chunks_exact(channels)
            .map(|pixel| pixel[channels - 1])
            .collect()
    });
    Ok(Picture {
        width,
        height,
        pixels,
        alpha,
        deep,
    })
}

/// Writes a PNG file.
pub fn write_png(picture: &Picture) -> PackResult<Vec<u8>> {
    let channels = if picture.alpha.is_some() { 4 } else { 3 };
    let depth = if picture.deep { 2 } else { 1 };
    let mut data = Vec::with_capacity(picture.pixels.len() * channels * depth);
    for (index, pixel) in picture.pixels.iter().enumerate() {
        let alpha = picture
            .alpha
            .as_ref()
            .map(|alpha| f32::from(alpha[index]) / 65_535.0);
        for value in pixel.iter().copied().chain(alpha) {
            if picture.deep {
                data.extend(quantize(value, 65_535.0).to_be_bytes());
            } else {
                data.push(quantize(value, 255.0) as u8);
            }
        }
    }
    encode_png(
        picture.width,
        picture.height,
        channels == 4,
        picture.deep,
        &data,
    )
}

/// Compresses finished bytes into a PNG file.
pub fn encode_png(
    width: usize,
    height: usize,
    alpha: bool,
    deep: bool,
    data: &[u8],
) -> PackResult<Vec<u8>> {
    let bad = |error: png::EncodingError| PackError::internal(format!("PNG: {error}"));
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width as u32, height as u32);
    encoder.set_color(if alpha {
        png::ColorType::Rgba
    } else {
        png::ColorType::Rgb
    });
    encoder.set_depth(if deep {
        png::BitDepth::Sixteen
    } else {
        png::BitDepth::Eight
    });
    let mut writer = encoder.write_header().map_err(bad)?;
    writer.write_image_data(data).map_err(bad)?;
    writer.finish().map_err(bad)?;
    Ok(file)
}

/// Nearest whole code value. NaN becomes 0.
pub fn quantize(value: f32, scale: f32) -> u16 {
    (value.clamp(0.0, 1.0) * scale).round() as u16
}

/// Layout of the samples in a Y4M file.
#[derive(Debug, Clone, PartialEq)]
pub struct Format {
    pub width: usize,
    pub height: usize,
    /// How many pixels share one chroma sample, across and down.
    across: usize,
    down: usize,
    bits: u32,
    full_range: bool,
    /// First line of the file. Output files get the same one.
    header: String,
}

/// Reads the frames of a Y4M file one after another.
pub struct Y4mReader<R> {
    input: BufReader<R>,
    pub format: Format,
    raw: Vec<u8>,
}

impl<R: Read> Y4mReader<R> {
    pub fn new(input: R) -> PackResult<Self> {
        let mut input = BufReader::with_capacity(1 << 20, input);
        let header = read_line(&mut input)?.ok_or_else(|| PackError::invalid("Y4M: empty file"))?;
        let format = Format::parse(header)?;
        let raw = vec![0; format.frame_bytes()];
        Ok(Self { input, format, raw })
    }

    /// Next frame, or `None` at the end.
    pub fn next_frame(&mut self) -> PackResult<Option<&[u8]>> {
        let Some(line) = read_line(&mut self.input)? else {
            return Ok(None);
        };
        if line != "FRAME" && !line.starts_with("FRAME ") {
            return Err(PackError::invalid(
                "Y4M: a frame does not begin where it should",
            ));
        }
        self.input.read_exact(&mut self.raw).map_err(|error| {
            PackError::invalid(format!("Y4M: the last frame is cut off: {error}"))
        })?;
        Ok(Some(&self.raw))
    }
}

fn read_line<R: BufRead>(input: &mut R) -> PackResult<Option<String>> {
    let bad = |error: std::io::Error| PackError::invalid(format!("Y4M: {error}"));
    let mut line = Vec::new();
    input
        .take(MAX_HEADER)
        .read_until(b'\n', &mut line)
        .map_err(bad)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.pop() != Some(b'\n') {
        return Err(PackError::invalid("Y4M: a header is too long"));
    }
    String::from_utf8(line)
        .map(Some)
        .map_err(|_| PackError::invalid("Y4M: a header is not text"))
}

impl Format {
    fn parse(header: String) -> PackResult<Self> {
        let mut words = header.split(' ');
        if words.next() != Some("YUV4MPEG2") {
            return Err(PackError::invalid("neither a PNG picture nor a Y4M video"));
        }
        let (mut width, mut height, mut layout, mut full_range) = (0, 0, "420", false);
        for word in words {
            let Some((kind, value)) = word.split_at_checked(1) else {
                continue;
            };
            match kind {
                "W" => width = value.parse().unwrap_or(0),
                "H" => height = value.parse().unwrap_or(0),
                "C" => layout = value,
                "X" if value == "COLORRANGE=FULL" => full_range = true,
                "I" if !matches!(value, "p" | "?") => {
                    return Err(PackError::unsupported("Y4M: interlaced video"));
                }
                _ => {}
            }
        }
        check_size(width, height)?;
        let (across, down, bits) = match layout {
            "420" | "420jpeg" | "420mpeg2" | "420paldv" => (2, 2, 8),
            "422" => (2, 1, 8),
            "444" => (1, 1, 8),
            "420p10" => (2, 2, 10),
            "422p10" => (2, 1, 10),
            "444p10" => (1, 1, 10),
            "420p12" => (2, 2, 12),
            "422p12" => (2, 1, 12),
            "444p12" => (1, 1, 12),
            other => return Err(PackError::unsupported(format!("Y4M: layout `{other}`"))),
        };
        Ok(Self {
            width,
            height,
            across,
            down,
            bits,
            full_range,
            header,
        })
    }

    fn chroma_size(&self) -> (usize, usize) {
        (
            self.width.div_ceil(self.across),
            self.height.div_ceil(self.down),
        )
    }

    fn sample_bytes(&self) -> usize {
        if self.bits > 8 {
            2
        } else {
            1
        }
    }

    pub fn frame_bytes(&self) -> usize {
        let (width, height) = self.chroma_size();
        (self.width * self.height + 2 * width * height) * self.sample_bytes()
    }

    /// Black, and the distance to white, of luma. Then the zero, and the full swing, of chroma.
    fn scales(&self) -> [f32; 4] {
        let unit = (1_u32 << (self.bits - 8)) as f32;
        let largest = ((1_u32 << self.bits) - 1) as f32;
        if self.full_range {
            [0.0, largest, 128.0 * unit, largest]
        } else {
            [16.0 * unit, 219.0 * unit, 128.0 * unit, 224.0 * unit]
        }
    }

    pub fn write_header(&self, out: &mut impl Write) -> std::io::Result<()> {
        writeln!(out, "{}", self.header)
    }

    /// Turns a stored frame into a picture. The space decides how luma was mixed.
    pub fn to_picture(&self, raw: &[u8], space: Space) -> Picture {
        let sample = |index: usize| -> f32 {
            if self.bits > 8 {
                f32::from(u16::from_le_bytes([raw[2 * index], raw[2 * index + 1]]))
            } else {
                f32::from(raw[index])
            }
        };
        let [black, luma_scale, zero, chroma_scale] = self.scales();
        let (red, blue) = space.luma_weights();
        let (chroma_width, chroma_height) = self.chroma_size();
        let first_blue = self.width * self.height;
        let first_red = first_blue + chroma_width * chroma_height;
        let mut pixels = Vec::with_capacity(first_blue);
        for y in 0..self.height {
            for x in 0..self.width {
                let luma = (sample(y * self.width + x) - black) / luma_scale;
                let chroma = y / self.down * chroma_width + x / self.across;
                let cb = (sample(first_blue + chroma) - zero) / chroma_scale;
                let cr = (sample(first_red + chroma) - zero) / chroma_scale;
                let r = luma + 2.0 * (1.0 - red) * cr;
                let b = luma + 2.0 * (1.0 - blue) * cb;
                pixels.push([r, (luma - red * r - blue * b) / (1.0 - red - blue), b]);
            }
        }
        Picture {
            width: self.width,
            height: self.height,
            pixels,
            alpha: None,
            deep: self.bits > 8,
        }
    }

    /// Turns a picture into a stored frame.
    pub fn from_picture(&self, picture: &Picture, space: Space, raw: &mut Vec<u8>) {
        let [black, luma_scale, zero, chroma_scale] = self.scales();
        let largest = ((1_u32 << self.bits) - 1) as f32;
        let (red, blue) = space.luma_weights();
        let (chroma_width, chroma_height) = self.chroma_size();
        let mut sums = vec![[0.0_f32; 3]; chroma_width * chroma_height];
        raw.clear();
        let mut put = |value: f32| {
            let value = value.clamp(0.0, largest).round() as u16;
            if self.bits > 8 {
                raw.extend(value.to_le_bytes());
            } else {
                raw.push(value as u8);
            }
        };
        for (index, pixel) in picture.pixels.iter().enumerate() {
            let [r, g, b] = pixel.map(|value| value.clamp(0.0, 1.0));
            let luma = red * r + (1.0 - red - blue) * g + blue * b;
            put(black + luma * luma_scale);
            let (x, y) = (index % self.width, index / self.width);
            let sum = &mut sums[y / self.down * chroma_width + x / self.across];
            sum[0] += (b - luma) / (2.0 * (1.0 - blue));
            sum[1] += (r - luma) / (2.0 * (1.0 - red));
            sum[2] += 1.0;
        }
        for plane in 0..2 {
            for sum in &sums {
                put(zero + sum[plane] / sum[2] * chroma_scale);
            }
        }
    }
}

/// Makes a picture at most `width` wide. Every new pixel is the mean of what it covers.
pub fn shrink(picture: Picture, width: usize) -> Picture {
    if picture.width <= width {
        return picture;
    }
    let height = (picture.height * width / picture.width).max(1);
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        let rows = y * picture.height / height..(y + 1) * picture.height / height;
        for x in 0..width {
            let columns = x * picture.width / width..(x + 1) * picture.width / width;
            let mut sum = [0.0; 3];
            for row in rows.clone() {
                let row = &picture.pixels[row * picture.width..][columns.clone()];
                for pixel in row {
                    sum.iter_mut()
                        .zip(pixel)
                        .for_each(|(sum, value)| *sum += value);
                }
            }
            let count = (rows.len() * columns.len()) as f32;
            pixels.push(sum.map(|value| value / count));
        }
    }
    Picture {
        width,
        height,
        pixels,
        alpha: None,
        deep: picture.deep,
    }
}
