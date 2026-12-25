//! Reads a picture of a page, flattens its paper to white and brings its staves to one size.

use crate::Problem;

/// Pixels that a page may have.
pub const MOST_PIXELS: usize = 40_000_000;
/// Distance between two staff lines after a page has been brought to size, in pixels.
pub const SPACE: f32 = 10.0;

/// The ink of a page: 0 is paper, 1 is black.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub wide: usize,
    pub high: usize,
    pub ink: Vec<f32>,
}

impl Page {
    pub fn empty(wide: usize, high: usize) -> Self {
        Self {
            wide,
            high,
            ink: vec![0.0; wide * high],
        }
    }

    /// Ink between the pixels; there is none outside the page.
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (left, top) = (x.floor(), y.floor());
        let (right, below) = (x - left, y - top);
        let (left, top) = (left as i32, top as i32);
        self.dot(left, top) * (1.0 - right) * (1.0 - below)
            + self.dot(left + 1, top) * right * (1.0 - below)
            + self.dot(left, top + 1) * (1.0 - right) * below
            + self.dot(left + 1, top + 1) * right * below
    }

    pub fn dot(&self, x: i32, y: i32) -> f32 {
        match (usize::try_from(x), usize::try_from(y)) {
            (Ok(x), Ok(y)) if x < self.wide && y < self.high => self.ink[y * self.wide + x],
            _ => 0.0,
        }
    }
}

/// A picture in shades of grey: 0 is black.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub wide: usize,
    pub high: usize,
    pub grey: Vec<u8>,
}

fn size(wide: usize, high: usize) -> Result<(), Problem> {
    if wide < 100 || high < 60 {
        return Err(Problem::Unreadable("the picture is too small".into()));
    }
    if wide.saturating_mul(high) > MOST_PIXELS {
        return Err(Problem::TooLarge(format!(
            "a page may have at most {} million pixels",
            MOST_PIXELS / 1_000_000
        )));
    }
    Ok(())
}

fn grey(pixel: &[u8]) -> u8 {
    let mix = |r: u8, g: u8, b: u8| {
        ((u32::from(r) * 77 + u32::from(g) * 151 + u32::from(b) * 28) >> 8) as u8
    };
    let over = |value: u8, solid: u8| 255 - (u32::from(255 - value) * u32::from(solid) / 255) as u8;
    match *pixel {
        [value] => value,
        [value, solid] => over(value, solid),
        [r, g, b] => mix(r, g, b),
        [r, g, b, solid] => over(mix(r, g, b), solid),
        _ => 255,
    }
}

impl Picture {
    /// Takes a picture whose pixels hold `samples` bytes each.
    pub fn shades(wide: usize, high: usize, bytes: &[u8], samples: usize) -> Result<Self, Problem> {
        size(wide, high)?;
        let shades: Vec<u8> = bytes.chunks_exact(samples.max(1)).map(grey).collect();
        if shades.len() != wide * high {
            return Err(Problem::Unreadable("the picture ends too early".into()));
        }
        Ok(Self {
            wide,
            high,
            grey: shades,
        })
    }

    /// Opens a PNG or a JPEG picture.
    pub fn open(bytes: &[u8]) -> Result<Self, Problem> {
        if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            Self::png(bytes)
        } else if bytes.starts_with(&[0xff, 0xd8]) {
            Self::jpeg(bytes)
        } else {
            Err(Problem::Unreadable(
                "give a PNG or JPEG picture, or a PDF".into(),
            ))
        }
    }

    /// A smaller PNG of the picture in 16 shades, at most `widest` pixels wide.
    pub fn small(&self, widest: usize) -> Result<Vec<u8>, Problem> {
        let wide = self.wide.min(widest.max(1));
        let high = (self.high * wide).div_ceil(self.wide);
        let row_bytes = wide.div_ceil(2);
        let mut rows = vec![0_u8; row_bytes * high];
        for (row, out) in rows.chunks_exact_mut(row_bytes).enumerate() {
            let top = row * self.wide / wide;
            let bottom = ((row + 1) * self.wide / wide).clamp(top + 1, self.high.max(top + 1));
            for column in 0..wide {
                let left = column * self.wide / wide;
                let right = ((column + 1) * self.wide / wide).max(left + 1);
                let (mut sum, mut count) = (0_u32, 0_u32);
                for line in top..bottom.min(self.high) {
                    for shade in &self.grey[line * self.wide + left..line * self.wide + right] {
                        sum += u32::from(*shade);
                        count += 1;
                    }
                }
                let shade = (sum + 8 * count) / (17 * count.max(1));
                out[column / 2] |= (shade.min(15) as u8) << (4 * (1 - column % 2));
            }
        }
        let broken = |error: png::EncodingError| Problem::Unreadable(error.to_string());
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, wide as u32, high as u32);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Four);
        let mut writer = encoder.write_header().map_err(broken)?;
        writer.write_image_data(&rows).map_err(broken)?;
        writer.finish().map_err(broken)?;
        Ok(bytes)
    }

    fn png(bytes: &[u8]) -> Result<Self, Problem> {
        let broken = |error: png::DecodingError| Problem::Unreadable(error.to_string());
        let mut decoder = png::Decoder::new_with_limits(
            std::io::Cursor::new(bytes),
            png::Limits {
                bytes: 170 * 1024 * 1024,
            },
        );
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(broken)?;
        let (wide, high) = (reader.info().width as usize, reader.info().height as usize);
        size(wide, high)?;
        let samples = reader.output_color_type().0.samples();
        let mut shades = Vec::with_capacity(wide * high);
        if reader.info().interlaced {
            let length = reader
                .output_buffer_size()
                .ok_or_else(|| Problem::TooLarge("the picture is too large".into()))?;
            let mut whole = vec![0; length];
            reader.next_frame(&mut whole).map_err(broken)?;
            shades.extend(whole.chunks_exact(samples).map(grey));
        } else {
            while let Some(row) = reader.next_row().map_err(broken)? {
                shades.extend(row.data().chunks_exact(samples).map(grey));
            }
        }
        if shades.len() != wide * high {
            return Err(Problem::Unreadable("the picture ends too early".into()));
        }
        Ok(Self {
            wide,
            high,
            grey: shades,
        })
    }

    fn jpeg(bytes: &[u8]) -> Result<Self, Problem> {
        use zune_jpeg::zune_core::bytestream::ZCursor;
        use zune_jpeg::zune_core::colorspace::ColorSpace;
        use zune_jpeg::zune_core::options::DecoderOptions;
        let broken =
            |error: zune_jpeg::errors::DecodeErrors| Problem::Unreadable(format!("{error:?}"));
        let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma);
        let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), options);
        decoder.decode_headers().map_err(broken)?;
        let (wide, high) = decoder
            .dimensions()
            .ok_or_else(|| Problem::Unreadable("the picture has no size".into()))?;
        size(wide, high)?;
        let shades = decoder.decode().map_err(broken)?;
        if shades.len() != wide * high {
            return Err(Problem::Unreadable("the picture ends too early".into()));
        }
        Ok(Self {
            wide,
            high,
            grey: shades,
        })
    }

    /// How bright the paper is around each cell of a coarse grid, and how dark the ink of the page is.
    fn paper(&self) -> (usize, Vec<f32>, f32) {
        let cell = (self.wide.max(self.high) / 40).max(16);
        let columns = self.wide.div_ceil(cell);
        let rows = self.high.div_ceil(cell);
        let mut paper = Vec::with_capacity(columns * rows);
        let mut all = [0_u32; 256];
        for row in 0..rows {
            for column in 0..columns {
                let mut counts = [0_u32; 256];
                for y in (row * cell..((row + 1) * cell).min(self.high)).step_by(2) {
                    let line = &self.grey[y * self.wide..(y + 1) * self.wide];
                    for value in &line[column * cell..((column + 1) * cell).min(self.wide)] {
                        counts[usize::from(*value)] += 1;
                    }
                }
                for (whole, part) in all.iter_mut().zip(counts) {
                    *whole += part;
                }
                paper.push(share(&counts, 0.8) as f32);
            }
        }
        (columns, paper, share(&all, 0.01) as f32)
    }

    /// The ink of the picture, made `scale` times as large and turned by `slope`.
    fn ink(&self, scale: f32) -> Page {
        let (columns, paper, black) = self.paper();
        let rows = paper.len() / columns;
        let cell = (self.wide.max(self.high) / 40).max(16) as f32;
        let wide = ((self.wide as f32 * scale).round() as usize).max(1);
        let high = ((self.high as f32 * scale).round() as usize).max(1);
        let mut page = Page::empty(wide, high);
        let across = Spread::new(self.wide, wide);
        let down = Spread::new(self.high, high);
        let mut line = vec![0.0_f32; wide];
        for y in 0..high {
            let out = &mut page.ink[y * wide..(y + 1) * wide];
            for (from, weight) in down.parts(y) {
                let row = &self.grey[from * self.wide..(from + 1) * self.wide];
                across.squeeze(row, &mut line);
                for (sum, value) in out.iter_mut().zip(&line) {
                    *sum += value * weight;
                }
            }
            let place = ((y as f32 / scale) / cell - 0.5).clamp(0.0, (rows - 1) as f32);
            let (above, part) = (place as usize, place.fract());
            let below = (above + 1).min(rows - 1);
            for (x, value) in out.iter_mut().enumerate() {
                let place = ((x as f32 / scale) / cell - 0.5).clamp(0.0, (columns - 1) as f32);
                let (left, inside) = (place as usize, place.fract());
                let right = (left + 1).min(columns - 1);
                let mix = |row: usize| {
                    paper[row * columns + left] * (1.0 - inside)
                        + paper[row * columns + right] * inside
                };
                let white = mix(above) * (1.0 - part) + mix(below) * part;
                *value = ((white - *value) / (white - black).max(60.0)).clamp(0.0, 1.0);
            }
        }
        page
    }

    /// The most common distance between two thin lines, in pixels. On a blurred page the lines are
    /// only grey.
    fn period(&self) -> Option<f32> {
        let shades = self.paper();
        [0.45, 0.2]
            .into_iter()
            .find_map(|ink| self.period_of(&shades, ink))
    }

    /// The same for lines with at least this part of the darkest ink.
    fn period_of(&self, shades: &(usize, Vec<f32>, f32), ink: f32) -> Option<f32> {
        let (columns, paper, black) = shades;
        let cell = (self.wide.max(self.high) / 40).max(16);
        let longest = (self.high / 8).clamp(12, 400);
        let mut votes = vec![0_u32; longest];
        let step = (self.wide / 700).max(1);
        for x in (0..self.wide).step_by(step) {
            let (mut dark, mut light, mut inside) = (0_usize, 0_usize, false);
            for y in 0..self.high {
                let white = paper[(y / cell) * columns + x / cell];
                let limit = (white * (1.0 - ink) + black * ink).min(white - 25.0);
                let now = f32::from(self.grey[y * self.wide + x]) < limit;
                if now && !inside {
                    let sum = dark + light;
                    if dark > 0 && sum < longest && dark * 5 < sum * 2 {
                        votes[sum] += 1;
                    }
                    (dark, light) = (0, 0);
                }
                inside = now;
                if now {
                    dark += 1;
                } else {
                    light += 1;
                }
            }
        }
        let around = |at: usize| -> u32 { votes[at - 1..=at + 1].iter().sum() };
        let best = (4..longest - 1).max_by_key(|at| around(*at))?;
        let seen = around(best);
        if seen < 200 {
            return None;
        }
        let sum: f32 = (best - 1..=best + 1)
            .map(|at| votes[at] as f32 * at as f32)
            .sum();
        Some(sum / seen as f32)
    }

    /// The page with staves of one size that lie level, and how much smaller the picture was.
    pub fn level(&self) -> Result<(Page, Back), Problem> {
        let period = self
            .period()
            .ok_or_else(|| Problem::NoMusic("there are no staff lines on the page".into()))?;
        let scale = SPACE / period;
        if !(0.05..=2.6).contains(&scale) {
            return Err(Problem::NoMusic(format!(
                "the staff lines are {period:.1} pixels apart, which is too few to read"
            )));
        }
        let page = self.ink(scale);
        let tilt = tilt(&page);
        let back = Back { scale, tilt };
        if tilt == 0.0 {
            return Ok((page, back));
        }
        let mut level = Page::empty(page.wide, page.high);
        for y in 0..page.high {
            for x in 0..page.wide {
                let (from_x, from_y) = back.turn(&page, x as f32, y as f32);
                level.ink[y * page.wide + x] = page.at(from_x, from_y);
            }
        }
        Ok((level, back))
    }
}

/// The way from a place on the level page to the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Back {
    pub scale: f32,
    /// Angle in radians.
    pub tilt: f32,
}

impl Back {
    fn turn(&self, page: &Page, x: f32, y: f32) -> (f32, f32) {
        let (sin, cos) = self.tilt.sin_cos();
        let (middle_x, middle_y) = (page.wide as f32 / 2.0, page.high as f32 / 2.0);
        let (x, y) = (x - middle_x, y - middle_y);
        (middle_x + x * cos - y * sin, middle_y + x * sin + y * cos)
    }

    pub fn place(&self, page: &Page, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = self.turn(page, x, y);
        (x / self.scale, y / self.scale)
    }
}

fn share(counts: &[u32; 256], part: f32) -> usize {
    let whole: u32 = counts.iter().sum();
    let mut below = 0;
    counts
        .iter()
        .position(|count| {
            below += count;
            below as f32 >= whole as f32 * part
        })
        .unwrap_or(255)
}

/// Which pixels of a long line go into each pixel of a shorter or longer one.
struct Spread {
    from: usize,
    ratio: f32,
}

impl Spread {
    fn new(from: usize, to: usize) -> Self {
        Self {
            from,
            ratio: from as f32 / to as f32,
        }
    }

    fn parts(&self, at: usize) -> Vec<(usize, f32)> {
        let width = self.ratio.max(1.0);
        let middle = (at as f32 + 0.5) * self.ratio;
        let (start, end) = (middle - width / 2.0, middle + width / 2.0);
        let mut parts = Vec::with_capacity(width as usize + 2);
        let mut whole = 0.0;
        for index in start.floor() as i64..end.ceil() as i64 {
            let inside = (end.min(index as f32 + 1.0) - start.max(index as f32)).max(0.0);
            if inside > 0.0 {
                parts.push((index.clamp(0, self.from as i64 - 1) as usize, inside));
                whole += inside;
            }
        }
        for part in &mut parts {
            part.1 /= whole;
        }
        parts
    }

    fn squeeze(&self, row: &[u8], out: &mut [f32]) {
        let width = self.ratio.max(1.0);
        for (at, value) in out.iter_mut().enumerate() {
            let middle = (at as f32 + 0.5) * self.ratio;
            let (start, end) = (middle - width / 2.0, middle + width / 2.0);
            let mut sum = 0.0;
            for index in start.floor() as i64..end.ceil() as i64 {
                let inside = (end.min(index as f32 + 1.0) - start.max(index as f32)).max(0.0);
                let index = index.clamp(0, self.from as i64 - 1) as usize;
                sum += inside * f32::from(row[index]);
            }
            *value = sum / width;
        }
    }
}

/// The angle at which the rows of the page are most uneven, which is when staff lines lie level.
fn tilt(page: &Page) -> f32 {
    let uneven = |slope: f32| -> f32 {
        let bands = 3;
        let mut sum = 0.0;
        for band in 0..bands {
            let mut rows = vec![0.0_f32; page.high];
            for x in (page.wide * band / bands..page.wide * (band + 1) / bands).step_by(5) {
                let shift = (x as f32 - page.wide as f32 / 2.0) * slope;
                let start = shift.round() as i64;
                for (y, row) in rows.iter_mut().enumerate() {
                    let from = y as i64 + start;
                    if from >= 0 && (from as usize) < page.high {
                        *row += page.ink[from as usize * page.wide + x];
                    }
                }
            }
            sum += rows
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).powi(2))
                .sum::<f32>();
        }
        sum
    };
    let best = |around: f32, step: f32, count: i32| {
        (-count..=count)
            .map(|index| around + index as f32 * step)
            .map(|slope| (uneven(slope), slope))
            .fold(
                (f32::MIN, 0.0),
                |best, next| if next.0 > best.0 { next } else { best },
            )
            .1
    };
    let coarse = best(0.0, 0.006, 17);
    let fine = best(coarse, 0.0015, 4);
    if fine.abs() < 0.002 {
        0.0
    } else {
        fine.atan()
    }
}
