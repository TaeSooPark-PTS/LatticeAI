//! Reads scanned point clouds and meshes, and sorts their points into a tree of ever finer tiles.

pub mod las;
pub mod ply;
mod surface;
#[cfg(test)]
mod tests;
pub mod tree;

use std::fmt;

use serde::{Deserialize, Serialize};

use tree::{Dot, Node, Taker, BITS};

/// Most points of one cloud that are kept. Larger clouds are thinned evenly.
pub const MOST_POINTS: u64 = 12_000_000;
/// Bytes that are read at a time.
const PIECE: usize = 4 * 1024 * 1024;

/// Why a cloud cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The bytes did not arrive, or the caller no longer wants the result.
    Stopped,
    /// The points are compressed.
    Compressed,
    Unknown,
    Damaged(&'static str),
    Unsupported(String),
    Empty,
    TooLarge(String),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => write!(f, "the file could not be read to its end"),
            Self::Compressed => write!(
                f,
                "this is a compressed LAZ file; save it as LAS first, for example with las2las"
            ),
            Self::Unknown => write!(f, "this is neither a LAS file nor a PLY file"),
            Self::Damaged(what) => write!(f, "the file is damaged: {what}"),
            Self::Unsupported(what) => write!(f, "{what} is not supported"),
            Self::Empty => write!(f, "the file has no points"),
            Self::TooLarge(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for Problem {}

/// Where the bytes of a file come from.
pub trait Source {
    fn size(&self) -> u64;
    /// Exactly `length` bytes, or a problem.
    fn read(&self, at: u64, length: usize) -> Result<Vec<u8>, Problem>;
}

impl Source for &[u8] {
    fn size(&self) -> u64 {
        self.len() as u64
    }

    fn read(&self, at: u64, length: usize) -> Result<Vec<u8>, Problem> {
        usize::try_from(at)
            .ok()
            .and_then(|at| self.get(at..at.checked_add(length)?))
            .map(<[u8]>::to_vec)
            .ok_or(Problem::Damaged("it ends too early"))
    }
}

/// One point as a file has it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub at: [f64; 3],
    pub colour: [u8; 3],
    pub intensity: u16,
    pub class: u8,
}

/// What the points carry besides their place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paint {
    Colour,
    Intensity,
    Plain,
}

/// A file format that can be walked through point by point.
pub trait Format {
    /// Name of the format, with its version.
    fn name(&self) -> String;
    fn paint(&self) -> Paint;
    /// Smallest step of a coordinate, where the format has one.
    fn step(&self) -> Option<f64>;
    /// Hands over every point in the order of the file.
    fn walk(
        &self,
        source: &dyn Source,
        each: &mut dyn FnMut(Point) -> Result<(), Problem>,
    ) -> Result<(), Problem>;
    /// Triangles of the file, and how many points are laid on them.
    fn surface(&self) -> (u64, u64) {
        (0, 0)
    }
}

/// How whole steps become places in the world.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub origin: [f64; 3],
    pub step: f64,
}

impl Frame {
    pub fn place(&self, steps: [u32; 3]) -> [f64; 3] {
        [0, 1, 2].map(|axis| self.origin[axis] + f64::from(steps[axis]) * self.step)
    }

    fn steps(&self, at: [f64; 3]) -> [u32; 3] {
        let last = f64::from((1u32 << BITS) - 1);
        [0, 1, 2].map(|axis| {
            ((at[axis] - self.origin[axis]) / self.step)
                .round()
                .clamp(0.0, last) as u32
        })
    }
}

/// What is known about a cloud after it was read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    pub format: String,
    pub paint: Paint,
    /// Points of the file, with the ones that were laid on its triangles.
    pub points: u64,
    pub kept: u64,
    /// Points without a place, or withdrawn by the maker of the file.
    pub left_out: u64,
    pub triangles: u64,
    /// Points that were laid on the triangles, so that surfaces look closed.
    pub laid: u64,
    /// Points that lie more than once on the same place, beyond what a tile holds.
    pub merged: u64,
    pub lowest: [f64; 3],
    pub highest: [f64; 3],
    pub strongest: u16,
    pub frame: Frame,
    /// No coordinate of a kept point was rounded.
    pub exact: bool,
    pub classes: Vec<u8>,
}

/// Finds out how a file is written.
pub fn open(source: &dyn Source) -> Result<Box<dyn Format>, Problem> {
    let start = source.read(0, source.size().min(4) as usize)?;
    if start == b"LASF" {
        return Ok(Box::new(las::Las::open(source)?));
    }
    if start.starts_with(b"ply") {
        return Ok(Box::new(ply::Ply::open(source)?));
    }
    Err(Problem::Unknown)
}

struct Survey {
    points: u64,
    left_out: u64,
    lowest: [f64; 3],
    highest: [f64; 3],
    strongest: u16,
    classes: [bool; 256],
}

fn survey(format: &dyn Format, source: &dyn Source) -> Result<Survey, Problem> {
    let mut found = Survey {
        points: 0,
        left_out: 0,
        lowest: [f64::INFINITY; 3],
        highest: [f64::NEG_INFINITY; 3],
        strongest: 0,
        classes: [false; 256],
    };
    format.walk(source, &mut |point| {
        if point.at.iter().any(|value| !value.is_finite()) {
            found.left_out += 1;
            return Ok(());
        }
        found.points += 1;
        for axis in 0..3 {
            found.lowest[axis] = found.lowest[axis].min(point.at[axis]);
            found.highest[axis] = found.highest[axis].max(point.at[axis]);
        }
        found.strongest = found.strongest.max(point.intensity);
        found.classes[usize::from(point.class)] = true;
        Ok(())
    })?;
    if found.points == 0 {
        return Err(Problem::Empty);
    }
    Ok(found)
}

/// The finest step with which the cloud fits, a whole multiple of the step of the file.
fn frame(survey: &Survey, step: Option<f64>) -> (Frame, bool) {
    let widest = (0..3)
        .map(|axis| survey.highest[axis] - survey.lowest[axis])
        .fold(0.0, f64::max);
    let most = f64::from((1u32 << BITS) - 1);
    let (step, exact) = match step {
        Some(step) => {
            let times = (widest / step / most - 1e-9).ceil().max(1.0);
            (step * times, times == 1.0)
        }
        None if widest > 0.0 => (widest / most, false),
        None => (1.0, true),
    };
    let origin = survey.lowest;
    (Frame { origin, step }, exact)
}

/// Scatters numbers evenly, so that a thinned cloud shows no stripes.
fn scattered(value: u64) -> u64 {
    let mut value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

/// Chooses `most` of `count` points: one from each of `most` runs of equal length.
struct Thinning {
    count: u64,
    most: u64,
    run: u64,
    next: u64,
}

impl Thinning {
    fn new(count: u64, most: u64) -> Self {
        let mut thinning = Self {
            count,
            most: most.min(count),
            run: 0,
            next: 0,
        };
        thinning.next = thinning.pick(0);
        thinning
    }

    fn pick(&self, run: u64) -> u64 {
        let edge =
            |run: u64| (u128::from(run) * u128::from(self.count) / u128::from(self.most)) as u64;
        let (from, to) = (edge(run), edge(run + 1));
        from + scattered(run) % (to - from)
    }

    fn keeps(&mut self, index: u64) -> bool {
        if self.run >= self.most || index != self.next {
            return false;
        }
        self.run += 1;
        if self.run < self.most {
            self.next = self.pick(self.run);
        }
        true
    }
}

fn paint_of(point: &Point, paint: Paint) -> u32 {
    let [low, high] = point.intensity.to_le_bytes();
    let [red, green, blue] = point.colour;
    u32::from_le_bytes(match paint {
        Paint::Colour => [red, green, blue, point.class],
        Paint::Intensity => [low, high, 0, point.class],
        Paint::Plain => [0, 0, 0, point.class],
    })
}

/// Reads a cloud, sorts it into tiles and hands them over one by one.
pub fn build(
    source: &dyn Source,
    most: u64,
    tile: &mut Taker<'_>,
) -> Result<(Facts, Vec<Node>), Problem> {
    let format = open(source)?;
    let found = survey(format.as_ref(), source)?;
    let (frame, exact) = frame(&found, format.step());
    let paint = format.paint();
    let mut thinning = Thinning::new(found.points, most.min(MOST_POINTS));
    let kept = thinning.most;
    let mut dots: Vec<Dot> = Vec::with_capacity(kept as usize);
    let mut index = 0;
    format.walk(source, &mut |point| {
        if point.at.iter().all(|value| value.is_finite()) {
            if thinning.keeps(index) {
                dots.push(tree::dot(frame.steps(point.at), paint_of(&point, paint)));
            }
            index += 1;
        }
        Ok(())
    })?;
    if dots.len() as u64 != kept {
        return Err(Problem::Damaged("it changed while it was read"));
    }
    let mut merged = 0;
    let nodes = tree::build(&mut dots, tile, &mut merged)?;
    let classes = (0..=u8::MAX)
        .filter(|class| found.classes[usize::from(*class)])
        .collect();
    let facts = Facts {
        format: format.name(),
        paint,
        points: found.points,
        kept,
        left_out: found.left_out,
        triangles: format.surface().0,
        laid: format.surface().1,
        merged,
        lowest: found.lowest,
        highest: found.highest,
        strongest: found.strongest,
        frame,
        exact,
        classes,
    };
    Ok((facts, nodes))
}
