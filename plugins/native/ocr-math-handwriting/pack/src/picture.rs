//! Pictures of regions as gray values, their lines of writing, and their size for a model.

use std::io::Cursor;
use std::ops::Range;

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

/// Most pixels of one region. A whole page in print quality is larger.
pub const MOST_PIXELS: usize = 6_000_000;

/// Gray values from 0 (black) to 1 (white).
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub gray: Vec<f32>,
}

/// Part of a picture in pixels from the top left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub across: Range<usize>,
    pub down: Range<usize>,
}

impl Picture {
    pub fn open(bytes: &[u8]) -> PackResult<Self> {
        let broken = |error: png::DecodingError| {
            PackError::invalid(format!("the picture is not a readable PNG: {error}"))
        };
        let mut decoder =
            png::Decoder::new_with_limits(Cursor::new(bytes), png::Limits { bytes: 64 << 20 });
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(broken)?;
        let (width, height) = (reader.info().width as usize, reader.info().height as usize);
        if width.saturating_mul(height) > MOST_PIXELS {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "cut the region out of the page first",
            ));
        }
        let size = reader
            .output_buffer_size()
            .ok_or_else(|| PackError::invalid("the picture is too large"))?;
        let mut pixels = vec![0; size];
        let frame = reader.next_frame(&mut pixels).map_err(broken)?;
        let samples = frame.color_type.samples();
        let value = |pixel: &[u8]| {
            let level = |at: usize| f32::from(pixel[at]) / 255.0;
            let (light, cover) = match samples {
                1 => (level(0), 1.0),
                2 => (level(0), level(1)),
                _ => {
                    let light = 0.299 * level(0) + 0.587 * level(1) + 0.114 * level(2);
                    (light, if samples == 4 { level(3) } else { 1.0 })
                }
            };
            light * cover + 1.0 - cover
        };
        let gray: Vec<f32> = pixels[..frame.buffer_size()]
            .chunks(samples)
            .map(value)
            .collect();
        Ok(Self {
            width,
            height,
            gray,
        }
        .dark_on_light())
    }

    /// Turns light writing on a dark board around.
    fn dark_on_light(mut self) -> Self {
        let limit = self.threshold();
        let dark = self.gray.iter().filter(|value| **value < limit).count();
        if dark * 2 > self.gray.len() {
            self.gray.iter_mut().for_each(|value| *value = 1.0 - *value);
        }
        self
    }

    /// Value that parts ink from paper best, after Otsu.
    fn threshold(&self) -> f32 {
        let mut counts = [0_u64; 256];
        for value in &self.gray {
            counts[(value * 255.0) as usize] += 1;
        }
        let total = self.gray.len() as f64;
        let all: f64 = counts
            .iter()
            .enumerate()
            .map(|(at, count)| at as f64 * *count as f64)
            .sum();
        let (mut below, mut sum, mut best) = (0.0, 0.0, (0.0, 0));
        for (at, count) in counts.iter().enumerate() {
            below += *count as f64;
            sum += at as f64 * *count as f64;
            if below == 0.0 || below == total {
                continue;
            }
            let distance = sum / below - (all - sum) / (total - below);
            let score = below * (total - below) * distance * distance;
            // WHY: two shades closer than this are shadows on empty paper, not ink.
            if score > best.0 && distance < -30.0 {
                best = (score, at + 1);
            }
        }
        best.1 as f32 / 255.0
    }

    /// Lines of writing from top to bottom, cut close to the ink.
    pub fn lines(&self) -> Vec<Area> {
        let limit = self.threshold();
        let ink = |x: usize, y: usize| self.gray[y * self.width + x] < limit;
        let rows: Vec<bool> = (0..self.height)
            .map(|y| (0..self.width).filter(|x| ink(*x, y)).count() >= 2)
            .collect();
        let mut bands = runs(&rows);
        let mut tall: Vec<usize> = bands.iter().map(Range::len).collect();
        tall.sort_unstable();
        let usual = tall.get(tall.len() * 3 / 4).copied().unwrap_or(0);
        // WHY: dots, accents and the bars of Korean vowels can stand apart from the line below them.
        let mut at = 0;
        while at + 1 < bands.len() {
            let gap = bands[at + 1].start - bands[at].end;
            let small = bands[at].len().min(bands[at + 1].len()) * 3 < usual;
            if small && gap * 3 < usual {
                bands[at].end = bands.remove(at + 1).end;
            } else {
                at += 1;
            }
        }
        bands.retain(|band| band.len() >= 4);
        bands
            .into_iter()
            .filter_map(|down| {
                let filled = |x: &usize| down.clone().any(|y| ink(*x, y));
                let start = (0..self.width).find(filled)?;
                let end = (0..self.width).rev().find(filled)? + 1;
                Some(Area {
                    across: start..end,
                    down,
                })
            })
            .collect()
    }

    /// Cuts a line that is wider than `most` at its widest gaps.
    pub fn split(&self, line: Area, most: usize) -> Vec<Area> {
        if line.across.len() <= most {
            return vec![line];
        }
        let limit = self.threshold();
        let empty: Vec<bool> = line
            .across
            .clone()
            .map(|x| {
                line.down
                    .clone()
                    .all(|y| self.gray[y * self.width + x] >= limit)
            })
            .collect();
        let quarter = line.across.len() / 4;
        let middle = runs(&empty)
            .into_iter()
            .filter(|gap| gap.start >= quarter && gap.end <= line.across.len() - quarter)
            .max_by_key(Range::len)
            .map_or(line.across.len() / 2, |gap| {
                usize::midpoint(gap.start, gap.end)
            });
        let cut = line.across.start + middle;
        let part = |across| Area {
            across,
            down: line.down.clone(),
        };
        let mut parts = self.split(part(line.across.start..cut), most);
        parts.extend(self.split(part(cut..line.across.end), most));
        parts
    }

    /// The writing alone, with an empty margin of so many hundredths of its height.
    pub fn framed(&self, margin: usize) -> Self {
        let lines = self.lines();
        let (Some(first), Some(last)) = (lines.first(), lines.last()) else {
            return self.clone();
        };
        let down = first.down.start..last.down.end;
        let across = lines.iter().fold(first.across.clone(), |all, line| {
            all.start.min(line.across.start)..all.end.max(line.across.end)
        });
        let margin = down.len().max(across.len() / 8) * margin / 100;
        let (width, height) = (across.len() + 2 * margin, down.len() + 2 * margin);
        let mut gray = vec![1.0; width * height];
        let rows = gray.chunks_mut(width).skip(margin);
        for (row, y) in rows.zip(down) {
            let own = &self.gray[y * self.width..][across.clone()];
            row[margin..margin + own.len()].copy_from_slice(own);
        }
        Self {
            width,
            height,
            gray,
        }
    }

    pub fn whole(&self) -> Area {
        Area {
            across: 0..self.width,
            down: 0..self.height,
        }
    }

    /// Another size of an area, smoothed when it gets smaller.
    pub fn scaled(&self, area: &Area, width: usize, height: usize) -> Self {
        self.resampled(area, width, height, &LINEAR)
    }

    fn resampled(&self, area: &Area, width: usize, height: usize, curve: &Curve) -> Self {
        let across = weights(area.across.len(), width, curve);
        let down = weights(area.down.len(), height, curve);
        let mut narrow = Vec::with_capacity(width * area.down.len());
        for y in area.down.clone() {
            let row = &self.gray[y * self.width + area.across.start..][..area.across.len()];
            narrow.extend(across.iter().map(|(start, part)| {
                part.iter()
                    .zip(&row[*start..])
                    .map(|(weight, value)| weight * value)
                    .sum::<f32>()
            }));
        }
        let mut gray = Vec::with_capacity(width * height);
        for (start, part) in &down {
            gray.extend((0..width).map(|x| {
                let column = part.iter().enumerate();
                column
                    .map(|(at, weight)| weight * narrow[(start + at) * width + x])
                    .sum::<f32>()
            }));
        }
        Self {
            width,
            height,
            gray,
        }
    }

    /// Three equal channels from -1 to 1, with white at the right up to `width`.
    pub fn channels(&self, width: usize) -> Vec<u8> {
        let mut plane = Vec::with_capacity(width * self.height * 4);
        for row in self.gray.chunks(self.width) {
            let padded = row
                .iter()
                .copied()
                .chain(std::iter::repeat(1.0))
                .take(width);
            plane.extend(padded.flat_map(|value| (value * 2.0 - 1.0).to_le_bytes()));
        }
        plane.repeat(3)
    }
}

impl Picture {
    /// One channel of `side` by `side` for the formula model: as large as it fits, at the top left.
    pub fn sheet(&self, side: usize) -> Vec<u8> {
        // WHY: the model was taught with this mean and spread of its pages, and zeros around them.
        const MEAN: f32 = 0.954_546_7;
        const SPREAD: f32 = 0.153_944_45;
        let long = self.width.max(self.height).max(1);
        let fit = |length: usize| (length * side + long / 2).div_euclid(long).clamp(1, side);
        let page = self.resampled(&self.whole(), fit(self.width), fit(self.height), &CUBIC);
        let mut sheet = vec![0.0; side * side];
        for (row, own) in sheet.chunks_mut(side).zip(page.gray.chunks(page.width)) {
            for (value, own) in row.iter_mut().zip(own) {
                *value = (own.clamp(0.0, 1.0) - MEAN) / SPREAD;
            }
        }
        sheet.into_iter().flat_map(f32::to_le_bytes).collect()
    }
}

fn runs(marks: &[bool]) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    for (at, _) in marks.iter().enumerate().filter(|(_, mark)| **mark) {
        match found.last_mut() {
            Some(run) if run.end == at => run.end += 1,
            _ => found.push(at..at + 1),
        }
    }
    found
}

/// How much a pixel counts by its distance, up to a reach.
struct Curve {
    reach: f32,
    share: fn(f32) -> f32,
}

const LINEAR: Curve = Curve {
    reach: 1.0,
    share: |far| (1.0 - far).max(0.0),
};

/// Keeps thin strokes sharper. The formula model was taught with pictures made this way.
const CUBIC: Curve = Curve {
    reach: 2.0,
    share: |far| match far {
        far if far < 1.0 => (1.5 * far - 2.5) * far * far + 1.0,
        far if far < 2.0 => ((-0.5 * far + 2.5) * far - 4.0) * far + 2.0,
        _ => 0.0,
    },
};

/// For every new pixel its first old one and the share of each.
fn weights(from: usize, to: usize, curve: &Curve) -> Vec<(usize, Vec<f32>)> {
    let scale = from as f32 / to as f32;
    let wide = scale.max(1.0);
    let reach = curve.reach * wide;
    let weight = |at: usize| {
        let center = (at as f32 + 0.5) * scale - 0.5;
        let start = (center - reach).ceil().max(0.0) as usize;
        let end = ((center + reach).floor() as usize).min(from - 1);
        let share = |old: usize| (curve.share)((old as f32 - center).abs() / wide);
        let mut part: Vec<f32> = (start..=end).map(share).collect();
        let sum = part.iter().sum::<f32>().max(1e-6);
        part.iter_mut().for_each(|value| *value /= sum);
        (start, part)
    };
    (0..to).map(weight).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paper(width: usize, height: usize, ink: &[(Range<usize>, Range<usize>)]) -> Picture {
        let mut gray = vec![0.95; width * height];
        for (across, down) in ink {
            for y in down.clone() {
                gray[y * width..][across.clone()].fill(0.1);
            }
        }
        Picture {
            width,
            height,
            gray,
        }
    }

    #[test]
    fn lines_keep_their_dots() {
        let picture = paper(
            200,
            100,
            &[(20..24, 10..13), (20..90, 16..36), (10..150, 60..80)],
        );
        let area = |across, down| Area { across, down };
        assert_eq!(
            picture.lines(),
            [area(20..90, 10..36), area(10..150, 60..80)]
        );
        assert!(paper(50, 50, &[]).lines().is_empty());
    }

    #[test]
    fn a_frame_holds_only_the_writing() {
        let picture = paper(300, 200, &[(100..180, 50..60), (90..120, 90..150)]);
        let framed = picture.framed(10);
        assert_eq!((framed.width, framed.height), (110, 120));
        assert!(framed.gray[..10 * 110].iter().all(|value| *value > 0.99));
        assert!((framed.gray[10 * 110 + 20] - 0.1).abs() < 1e-6);
        assert_eq!(paper(50, 50, &[]).framed(10).width, 50);
    }

    #[test]
    fn a_long_line_is_cut_between_words() {
        let picture = paper(
            400,
            30,
            &[(0..180, 5..25), (200..260, 5..25), (264..400, 5..25)],
        );
        let parts = picture.split(picture.whole(), 250);
        assert_eq!(
            parts
                .iter()
                .map(|part| part.across.clone())
                .collect::<Vec<_>>(),
            [0..190, 190..400]
        );
    }

    #[test]
    fn a_sheet_holds_the_picture_at_its_top_left() {
        let picture = paper(200, 50, &[(0..200, 0..50)]);
        let sheet = picture.sheet(40);
        let sheet: Vec<f32> = sheet
            .as_chunks::<4>()
            .0
            .iter()
            .map(|value| f32::from_le_bytes(*value))
            .collect();
        assert_eq!(sheet.len(), 40 * 40);
        assert!(sheet[..40 * 10].iter().all(|value| *value < -5.0));
        assert!(sheet[40 * 10..].iter().all(|value| *value == 0.0));
    }

    #[test]
    fn a_new_size_keeps_the_shades() {
        let picture = paper(90, 60, &[(0..45, 0..60)]);
        for (width, height) in [(30, 20), (180, 120), (7, 90)] {
            let new = picture.scaled(&picture.whole(), width, height);
            assert_eq!(new.gray.len(), width * height);
            assert!((new.gray[0] - 0.1).abs() < 1e-4 && (new.gray[width - 1] - 0.95).abs() < 1e-4);
        }
        let new = picture.scaled(&picture.whole(), 30, 20);
        assert_eq!(new.channels(40).len(), 3 * 40 * 20 * 4);
    }
}
