//! Reads a scanned map and finds the ink of the contours.

use std::collections::VecDeque;

/// Pixels that one map may have, so that everything fits into the memory of a pack.
pub const MOST_PIXELS: usize = 24_000_000;

/// Colour of the lines that are looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    /// Brown lines when the map has them, dark lines otherwise.
    Auto,
    Dark,
    Colour([u8; 3]),
}

/// Part of the picture that is read, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub left: usize,
    pub top: usize,
    pub width: usize,
    pub height: usize,
}

/// One bit of a picture for every pixel, kept as a byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mask {
    pub width: usize,
    pub height: usize,
    pub on: Vec<u8>,
}

impl Mask {
    pub fn empty(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            on: vec![0; width * height],
        }
    }

    pub fn get(&self, x: i32, y: i32) -> bool {
        self.at(x, y).is_some_and(|index| self.on[index] != 0)
    }

    pub fn at(&self, x: i32, y: i32) -> Option<usize> {
        let (x, y) = (usize::try_from(x).ok()?, usize::try_from(y).ok()?);
        (x < self.width && y < self.height).then_some(y * self.width + x)
    }

    pub fn place(&self, index: usize) -> (i32, i32) {
        ((index % self.width) as i32, (index / self.width) as i32)
    }
}

/// The eight neighbours of a pixel in the order of the clock, from the top.
pub const AROUND: [(i32, i32); 8] = [
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
];

struct Votes {
    dark: Vec<u8>,
    brown: Vec<u8>,
}

fn darkness([r, g, b]: [u8; 3]) -> u8 {
    255 - ((u32::from(r) * 77 + u32::from(g) * 150 + u32::from(b) * 29) >> 8) as u8
}

/// How brown a colour is. Grey, black, blue and green have none of it.
fn brownness([r, g, b]: [u8; 3]) -> u8 {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    if r <= g || g < b || r - b < 24 || (r - g) * 5 < r - b {
        return 0;
    }
    ((r - b) * 2).clamp(0, 255) as u8
}

fn likeness(found: [u8; 3], wanted: [u8; 3]) -> u8 {
    let far: i32 = (0..3)
        .map(|k| (i32::from(found[k]) - i32::from(wanted[k])).pow(2))
        .sum();
    255 - f64::from(far).sqrt().min(255.0) as u8
}

/// The value that splits a picture best into ink and paper.
fn split(values: &[u8]) -> u8 {
    let mut counts = [0_u64; 256];
    for value in values {
        counts[usize::from(*value)] += 1;
    }
    let all: u64 = counts.iter().sum();
    let total: f64 = (0..256).map(|v| v as f64 * counts[v] as f64).sum();
    let (mut below, mut sum, mut best) = (0_u64, 0.0, (0.0, 128));
    for (value, count) in counts.iter().enumerate() {
        below += count;
        sum += value as f64 * *count as f64;
        let above = all - below;
        if below == 0 || above == 0 {
            continue;
        }
        let gap = sum / below as f64 - (total - sum) / above as f64;
        let spread = below as f64 * above as f64 * gap * gap;
        if spread > best.0 {
            best = (spread, value);
        }
    }
    best.1 as u8
}

/// Mixes every pixel with its neighbours, so that the grain of a scan does not look like ink.
fn soften(values: &mut [u8], width: usize) {
    let mix =
        |a: u8, b: u8, c: u8| ((u16::from(a) + 2 * u16::from(b) + u16::from(c) + 2) / 4) as u8;
    for row in values.chunks_exact_mut(width) {
        let mut before = row[0];
        for x in 0..width {
            let own = row[x];
            let after = row.get(x + 1).copied().unwrap_or(own);
            row[x] = mix(before, own, after);
            before = own;
        }
    }
    let rows = values.len() / width;
    let mut above: Vec<u8> = values[..width].to_vec();
    for y in 0..rows {
        for x in 0..width {
            let own = values[y * width + x];
            let below = values.get((y + 1) * width + x).copied().unwrap_or(own);
            values[y * width + x] = mix(above[x], own, below);
            above[x] = own;
        }
    }
}

/// The value that half of the pixels do not exceed.
fn middle(values: &[u8]) -> u8 {
    let mut counts = [0_usize; 256];
    for value in values {
        counts[usize::from(*value)] += 1;
    }
    let mut below = 0;
    let found = counts.iter().position(|count| {
        below += count;
        below * 2 >= values.len()
    });
    found.unwrap_or(0) as u8
}

/// The ink of a map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    pub ink: Mask,
    /// Also holds fainter pixels, because the thin strokes of numbers often are.
    pub faint: Mask,
}

/// Reads a PNG picture and keeps the pixels that belong to the ink.
pub fn read(png: &[u8], ink: Ink, area: Option<Area>) -> Result<Scan, String> {
    let mut decoder = png::Decoder::new_with_limits(
        std::io::Cursor::new(png),
        png::Limits {
            bytes: 64 * 1024 * 1024,
        },
    );
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|error| format!("this is not a PNG picture: {error}"))?;
    let (wide, high) = (reader.info().width as usize, reader.info().height as usize);
    if reader.info().interlaced {
        return Err("save the picture without interlacing".into());
    }
    let area = area.unwrap_or(Area {
        left: 0,
        top: 0,
        width: wide,
        height: high,
    });
    let fits = |start: usize, length: usize, whole: usize| {
        length > 0 && start.checked_add(length).is_some_and(|end| end <= whole)
    };
    if !fits(area.left, area.width, wide) || !fits(area.top, area.height, high) {
        return Err(format!(
            "the area lies outside the picture of {wide} by {high} pixels"
        ));
    }
    if area.width.saturating_mul(area.height) > MOST_PIXELS {
        return Err(format!(
            "the map has more than {} million pixels; choose an area of it",
            MOST_PIXELS / 1_000_000
        ));
    }
    let samples = reader.output_color_type().0.samples();
    let mut votes = Votes {
        dark: Vec::with_capacity(area.width * area.height),
        brown: Vec::new(),
    };
    let coloured = samples >= 3 && ink == Ink::Auto;
    let mut line = 0;
    while let Some(row) = reader
        .next_row()
        .map_err(|error| format!("the picture is damaged: {error}"))?
    {
        if line >= area.top && line < area.top + area.height {
            for pixel in row
                .data()
                .chunks_exact(samples)
                .skip(area.left)
                .take(area.width)
            {
                let (colour, solid) = match *pixel {
                    [grey] => ([grey; 3], 255),
                    [grey, solid] => ([grey; 3], solid),
                    [r, g, b] => ([r, g, b], 255),
                    [r, g, b, solid] => ([r, g, b], solid),
                    _ => return Err("this kind of picture is not known".into()),
                };
                let seen = |value: u8| (u32::from(value) * u32::from(solid) / 255) as u8;
                votes.dark.push(match ink {
                    Ink::Colour(wanted) => seen(likeness(colour, wanted)),
                    _ => seen(darkness(colour)),
                });
                if coloured {
                    votes.brown.push(seen(brownness(colour)));
                }
            }
        }
        line += 1;
    }
    let mut chosen = votes.dark;
    if chosen.len() != area.width * area.height {
        return Err("the picture ends too early".into());
    }
    soften(&mut chosen, area.width);
    if coloured {
        soften(&mut votes.brown, area.width);
        let brown = votes.brown.iter().filter(|value| **value > 80).count();
        if brown * 400 > votes.brown.len() {
            chosen = votes.brown;
        }
    }
    let limit = match ink {
        Ink::Colour(_) => split(&chosen).max(150),
        _ => split(&chosen).max(24),
    };
    let paper = middle(&chosen);
    let fainter = paper.saturating_add((f64::from(limit.saturating_sub(paper)) * 0.62) as u8);
    let faint = chosen
        .iter()
        .map(|value| u8::from(*value > fainter))
        .collect();
    for value in &mut chosen {
        *value = u8::from(*value > limit);
    }
    let mask = |on| Mask {
        width: area.width,
        height: area.height,
        on,
    };
    Ok(Scan {
        ink: mask(chosen),
        faint: mask(faint),
    })
}

/// A connected piece of ink.
#[derive(Debug, Clone)]
pub struct Piece {
    pub pixels: Vec<u32>,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Piece {
    pub fn width(&self) -> i32 {
        self.right - self.left + 1
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top + 1
    }

    pub fn longest(&self) -> i32 {
        self.width().max(self.height())
    }

    pub fn middle(&self) -> (f64, f64) {
        (
            f64::from(self.left + self.right) / 2.0,
            f64::from(self.top + self.bottom) / 2.0,
        )
    }
}

/// Finds the pieces that are at most `longest` pixels wide and high. Larger ones are only walked.
pub fn small_pieces(mask: &Mask, longest: i32) -> Vec<Piece> {
    let mut seen = vec![false; mask.on.len()];
    let mut found = Vec::new();
    let mut queue = VecDeque::new();
    for start in 0..mask.on.len() {
        if mask.on[start] == 0 || seen[start] {
            continue;
        }
        let (x, y) = mask.place(start);
        let mut piece = Piece {
            pixels: Vec::new(),
            left: x,
            top: y,
            right: x,
            bottom: y,
        };
        seen[start] = true;
        queue.push_back(start);
        while let Some(index) = queue.pop_front() {
            let (x, y) = mask.place(index);
            piece.left = piece.left.min(x);
            piece.right = piece.right.max(x);
            piece.top = piece.top.min(y);
            piece.bottom = piece.bottom.max(y);
            if piece.longest() <= longest {
                piece.pixels.push(index as u32);
            }
            for (dx, dy) in AROUND {
                if let Some(next) = mask.at(x + dx, y + dy) {
                    if mask.on[next] != 0 && !seen[next] {
                        seen[next] = true;
                        queue.push_back(next);
                    }
                }
            }
        }
        if piece.longest() <= longest {
            found.push(piece);
        }
    }
    found
}

/// The usual width of a line, from the share of ink that lies at an edge.
pub fn stroke(mask: &Mask) -> f64 {
    let (mut ink, mut runs) = (0_u64, 0_u64);
    for row in mask.on.chunks_exact(mask.width) {
        let mut last = 0;
        for on in row {
            ink += u64::from(*on);
            runs += u64::from(*on == 1 && last == 0);
            last = *on;
        }
    }
    for x in 0..mask.width {
        let mut last = 0;
        for y in 0..mask.height {
            let on = mask.on[y * mask.width + x];
            runs += u64::from(on == 1 && last == 0);
            last = on;
        }
    }
    if runs == 0 {
        return 1.0;
    }
    (ink as f64 * 4.0 * std::f64::consts::FRAC_1_PI / runs as f64).max(1.0)
}

fn ring(mask: &Mask, x: i32, y: i32) -> [bool; 8] {
    AROUND.map(|(dx, dy)| mask.get(x + dx, y + dy))
}

/// Thins every line to one pixel and keeps what is connected connected.
pub fn thin(mask: &mut Mask) {
    let mut ink: Vec<u32> = (0..mask.on.len() as u32)
        .filter(|index| mask.on[*index as usize] != 0)
        .collect();
    loop {
        let before = ink.len();
        for second in [false, true] {
            let gone: Vec<u32> = ink
                .iter()
                .copied()
                .filter(|index| {
                    let (x, y) = mask.place(*index as usize);
                    let near = ring(mask, x, y);
                    let count = near.iter().filter(|on| **on).count();
                    let steps = (0..8).filter(|k| !near[*k] && near[(k + 1) % 8]).count();
                    let [top, _, right, _, bottom, _, left, _] = near;
                    let edge = if second {
                        !(top && right && left) && !(top && bottom && left)
                    } else {
                        !(top && right && bottom) && !(right && bottom && left)
                    };
                    (2..=6).contains(&count) && steps == 1 && edge
                })
                .collect();
            for index in &gone {
                mask.on[*index as usize] = 0;
            }
            ink.retain(|index| mask.on[*index as usize] != 0);
        }
        if ink.len() == before {
            break;
        }
    }
    for index in ink {
        let (x, y) = mask.place(index as usize);
        let near = ring(mask, x, y);
        let corner = (0..4).any(|k| near[k * 2] && near[(k * 2 + 2) % 8]);
        if corner && pieces_around(&near) == 1 && near.iter().filter(|on| **on).count() < 7 {
            mask.on[index as usize] = 0;
        }
    }
}

/// Number of separate groups among the neighbours of a pixel.
fn pieces_around(near: &[bool; 8]) -> usize {
    let mut joined = *near;
    for k in 0..4 {
        if near[k * 2] && near[(k * 2 + 2) % 8] {
            joined[k * 2 + 1] = true;
        }
    }
    let steps = (0..8)
        .filter(|k| !joined[*k] && joined[(k + 1) % 8])
        .count();
    if steps == 0 && joined[0] {
        1
    } else {
        steps
    }
}
