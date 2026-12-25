//! LAS 1.0 to 1.4, without compression.

use crate::{Format, Paint, Point, Problem, Source, PIECE};

/// What one of the eleven point formats looks like.
#[derive(Debug, Clone, Copy)]
struct Layout {
    length: usize,
    class: usize,
    colour: Option<usize>,
}

const fn layout(length: usize, class: usize, colour: Option<usize>) -> Layout {
    Layout {
        length,
        class,
        colour,
    }
}

const LAYOUTS: [Layout; 11] = [
    layout(20, 15, None),
    layout(28, 15, None),
    layout(26, 15, Some(20)),
    layout(34, 15, Some(28)),
    layout(57, 15, None),
    layout(63, 15, Some(28)),
    layout(30, 16, None),
    layout(36, 16, Some(30)),
    layout(38, 16, Some(30)),
    layout(59, 16, None),
    layout(67, 16, Some(30)),
];

/// An opened LAS file.
#[derive(Debug)]
pub struct Las {
    version: (u8, u8),
    kind: u8,
    layout: Layout,
    length: usize,
    start: u64,
    count: u64,
    scale: [f64; 3],
    offset: [f64; 3],
    /// Colours use only the lower half of their 16 bits, as some programs write them.
    small_colours: bool,
}

fn word(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn double(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn quad(bytes: &[u8], at: usize) -> u64 {
    u64::from(double(bytes, at)) | u64::from(double(bytes, at + 4)) << 32
}

fn triple(bytes: &[u8], at: usize) -> [f64; 3] {
    [0, 8, 16].map(|step| f64::from_bits(quad(bytes, at + step)))
}

impl Las {
    pub fn open(source: &dyn Source) -> Result<Self, Problem> {
        let head = source.read(0, 227)?;
        let version = (head[24], head[25]);
        if version.0 != 1 || version.1 > 4 {
            return Err(Problem::Unsupported(format!(
                "LAS {}.{}",
                version.0, version.1
            )));
        }
        let kind = head[104];
        if kind & 0xc0 != 0 {
            return Err(Problem::Compressed);
        }
        let layout = *LAYOUTS
            .get(usize::from(kind))
            .ok_or_else(|| Problem::Unsupported(format!("the point format {kind}")))?;
        let length = usize::from(word(&head, 105));
        if length < layout.length {
            return Err(Problem::Damaged("its points are shorter than their format"));
        }
        let start = u64::from(double(&head, 96));
        let mut count = u64::from(double(&head, 107));
        if version.1 == 4 && word(&head, 94) >= 375 {
            count = quad(&source.read(247, 8)?, 0);
        }
        if count == 0 {
            return Err(Problem::Empty);
        }
        let end = count
            .checked_mul(length as u64)
            .and_then(|bytes| bytes.checked_add(start));
        if start < 227 || end.is_none_or(|end| end > source.size()) {
            return Err(Problem::Damaged("it has fewer points than it says"));
        }
        let (scale, offset) = (triple(&head, 131), triple(&head, 155));
        if scale
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
            || offset.iter().any(|value| !value.is_finite())
        {
            return Err(Problem::Damaged("its scale is no number above zero"));
        }
        let mut las = Self {
            version,
            kind,
            layout,
            length,
            start,
            count,
            scale,
            offset,
            small_colours: false,
        };
        match las.strongest_colour(source)? {
            0 => las.layout.colour = None,
            1..=255 => las.small_colours = true,
            _ => {}
        }
        Ok(las)
    }

    fn colours(&self, point: &[u8]) -> Option<[u16; 3]> {
        let at = self.layout.colour?;
        Some([0, 2, 4].map(|step| word(point, at + step)))
    }

    /// The highest part of a colour at up to 64 places of the file. Zero when there is no colour.
    fn strongest_colour(&self, source: &dyn Source) -> Result<u16, Problem> {
        if self.layout.colour.is_none() {
            return Ok(0);
        }
        let looks = self.count.min(64);
        let mut strongest = 0;
        for look in 0..looks {
            let first = look * (self.count / looks);
            let points = (self.count - first).min(512) as usize;
            let bytes = source.read(
                self.start + first * self.length as u64,
                points * self.length,
            )?;
            let here = bytes
                .chunks_exact(self.length)
                .filter_map(|point| self.colours(point))
                .flatten()
                .max();
            strongest = strongest.max(here.unwrap_or(0));
        }
        Ok(strongest)
    }

    /// Points that the maker of the file withdrew.
    fn withdrawn(&self, point: &[u8]) -> bool {
        if self.kind < 6 {
            point[15] & 0x80 != 0
        } else {
            point[15] & 0x04 != 0
        }
    }

    fn point(&self, bytes: &[u8]) -> Point {
        let mut at = [0, 1, 2].map(|axis| {
            let steps = double(bytes, axis * 4).cast_signed();
            f64::from(steps) * self.scale[axis] + self.offset[axis]
        });
        if self.withdrawn(bytes) {
            at = [f64::NAN; 3];
        }
        let colour = self.colours(bytes).map_or([0; 3], |values| {
            values.map(|value| {
                if self.small_colours {
                    value.min(255) as u8
                } else {
                    (value >> 8) as u8
                }
            })
        });
        let class = bytes[self.layout.class];
        Point {
            at,
            colour,
            intensity: word(bytes, 12),
            class: if self.kind < 6 { class & 0x1f } else { class },
        }
    }
}

impl Format for Las {
    fn name(&self) -> String {
        format!(
            "LAS {}.{}, point format {}",
            self.version.0, self.version.1, self.kind
        )
    }

    fn paint(&self) -> Paint {
        if self.layout.colour.is_some() {
            Paint::Colour
        } else {
            Paint::Intensity
        }
    }

    fn step(&self) -> Option<f64> {
        let [x, y, z] = self.scale;
        (x == y && y == z).then_some(x)
    }

    fn walk(
        &self,
        source: &dyn Source,
        each: &mut dyn FnMut(Point) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        let at_once = (PIECE / self.length) as u64;
        let mut first = 0;
        while first < self.count {
            let points = (self.count - first).min(at_once);
            let bytes = source.read(
                self.start + first * self.length as u64,
                points as usize * self.length,
            )?;
            for point in bytes.chunks_exact(self.length) {
                each(self.point(point))?;
            }
            first += points;
        }
        Ok(())
    }
}
