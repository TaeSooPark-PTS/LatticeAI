//! Turns scanned contours into lines that never cross, gives them heights, and rebuilds the ground.

pub mod digits;
pub mod ground;
pub mod heights;
pub mod ink;
#[cfg(test)]
mod tests;
pub mod tidy;
pub mod trace;
mod write;

use serde::{Deserialize, Serialize};

use digits::Number;
use ground::Grid;
use heights::{Basis, Height, Known, Nest};
use ink::{Area, Ink};
use tidy::{Line, Tidied, PARTS};

pub use write::{ascii_grid, geojson, svg};

/// A height that someone wrote down for a place of the map.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub x: f64,
    pub y: f64,
    pub height: f64,
}

/// Where the map lies in the world: the place of its upper left corner, and the size of a pixel.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub left: f64,
    pub top: f64,
    pub pixel: f64,
}

/// What is known about a map before it is read.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub ink: Ink,
    pub area: Option<Area>,
    /// Height between two contours.
    pub interval: f64,
    pub labels: Vec<Label>,
    /// The widest gap that is closed, in pixels.
    pub gap: Option<f64>,
    /// How far a line may lie from the ink, in pixels.
    pub detail: f64,
    /// Pixels for one cell of the grid.
    pub cell: Option<f64>,
    pub frame: Option<Frame>,
}

impl Default for Ask {
    fn default() -> Self {
        Self {
            ink: Ink::Auto,
            area: None,
            interval: 10.0,
            labels: Vec::new(),
            gap: None,
            detail: 0.6,
            cell: None,
            frame: None,
        }
    }
}

/// A label, and what became of it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    pub source: Source,
    pub state: State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Given,
    Read,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Used,
    /// The number was not clear enough to read.
    Unread,
    /// No contour is close to it.
    FarFromLines,
    /// It is no step of the interval.
    OffInterval,
    /// It contradicts surer labels.
    Contradicts,
}

/// A map as lines.
#[derive(Debug, Clone)]
pub struct Map {
    pub width: usize,
    pub height: usize,
    pub stroke: f64,
    pub lines: Vec<Line>,
    pub heights: Vec<Height>,
    pub base: f64,
    pub interval: f64,
    pub labels: Vec<Placed>,
    pub tidied: Tidied,
    /// Crossings and touches that are left. It is counted again at the very end.
    pub crossings: usize,
    pub grid: Option<Grid>,
    pub frame: Frame,
}

impl Map {
    /// Height of a line in the unit of the map.
    pub fn height_of(&self, line: usize) -> Option<f64> {
        let height = self.heights[line];
        (height.basis != Basis::Undecided).then_some(self.base + height.step as f64 * self.interval)
    }

    pub fn count(&self, basis: Basis) -> usize {
        self.heights.iter().filter(|h| h.basis == basis).count()
    }
}

/// Distance from a place to a line, in pixels.
fn away(line: &Line, (x, y): (f64, f64)) -> f64 {
    let (x, y) = (x * PARTS as f64, y * PARTS as f64);
    (0..line.segments())
        .map(|piece| {
            let (a, b) = line.segment(piece);
            let (ax, ay) = (a.0 as f64, a.1 as f64);
            let (dx, dy) = (b.0 as f64 - ax, b.1 as f64 - ay);
            let long = (dx * dx + dy * dy).max(1.0);
            let part = (((x - ax) * dx + (y - ay) * dy) / long).clamp(0.0, 1.0);
            (x - ax - dx * part).hypot(y - ay - dy * part)
        })
        .fold(f64::MAX, f64::min)
        / PARTS as f64
}

fn closest(lines: &[Line], at: (f64, f64)) -> Option<(usize, f64)> {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| (index, away(line, at)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

struct Labelled {
    placed: Vec<Placed>,
    known: Vec<Known>,
    /// Which label each known height came from.
    from: Vec<usize>,
    base: f64,
}

/// The open line that ends closest to a place. A number often stands where a line stops.
fn closest_end(lines: &[Line], at: (f64, f64), reach: f64) -> Option<(usize, f64)> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !line.closed)
        .flat_map(|(index, line)| [line.places.first(), line.places.last()].map(|end| (index, end)))
        .filter_map(|(index, end)| {
            let (x, y) = end?;
            let far = (*x as f64 / PARTS as f64 - at.0).hypot(*y as f64 / PARTS as f64 - at.1);
            (far <= reach).then_some((index, far))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

fn place_labels(ask: &Ask, lines: &[Line], numbers: &[Number], stroke: f64) -> Labelled {
    let mut read: Vec<&Number> = numbers.iter().collect();
    read.sort_by(|a, b| b.clear.total_cmp(&a.clear));
    let given = ask.labels.iter().map(|label| {
        let at = (label.x, label.y);
        (at, Some(label.height), Source::Given, stroke * 4.0 + 24.0)
    });
    let found = read.iter().map(|number| {
        let value = number.value.map(f64::from);
        (number.at, value, Source::Read, number.size * 0.9)
    });
    let mut result = Labelled {
        placed: Vec::new(),
        known: Vec::new(),
        from: Vec::new(),
        base: 0.0,
    };
    let rest = |height: f64| height.rem_euclid(ask.interval);
    let common = |height: &f64| {
        let same = |other: &&&Number| other.value.is_some_and(|v| rest(v.into()) == rest(*height));
        read.iter().filter(same).count()
    };
    let base = match ask.labels.first() {
        Some(label) => Some(rest(label.height)),
        None => read
            .iter()
            .filter_map(|number| number.value.map(f64::from))
            .min_by_key(|height| (std::cmp::Reverse(common(height)), rest(*height) as u64))
            .map(rest),
    };
    for ((x, y), height, source, reach) in given.chain(found) {
        let mut state = State::Used;
        match height {
            None => state = State::Unread,
            Some(height) => {
                let steps = (height - base.unwrap_or(0.0)) / ask.interval;
                let line = closest(lines, (x, y))
                    .filter(|(_, far)| *far <= reach)
                    .or_else(|| closest_end(lines, (x, y), reach * 2.4));
                match line {
                    _ if (steps - steps.round()).abs() > 0.01 => state = State::OffInterval,
                    Some((line, _)) => {
                        result.known.push(Known {
                            line,
                            step: steps.round() as i64,
                            given: source == Source::Given,
                        });
                        result.from.push(result.placed.len());
                    }
                    None => state = State::FarFromLines,
                }
            }
        }
        let tenth = |value: f64| (value * 10.0).round() / 10.0;
        result.placed.push(Placed {
            x: tenth(x),
            y: tenth(y),
            height,
            source,
            state,
        });
    }
    result.base = base.unwrap_or(0.0);
    result
}

/// Reads a scanned map. `step` hears how far the work is, and stops it by answering `false`.
pub fn read(png: &[u8], ask: &Ask, step: &mut dyn FnMut(u32, &str) -> bool) -> Result<Map, String> {
    if !(ask.interval.is_finite() && ask.interval > 0.0) {
        return Err("the height between two contours must be more than 0".into());
    }
    let mut go = |part: u32, what: &str| {
        if step(part, what) {
            Ok(())
        } else {
            Err("stopped".to_owned())
        }
    };
    go(50, "Reading the picture")?;
    let ink::Scan {
        ink: mut mask,
        faint,
    } = ink::read(png, ask.ink, ask.area)?;
    let stroke = ink::stroke(&mask);
    let share =
        mask.on.iter().map(|on| usize::from(*on)).sum::<usize>() as f64 / mask.on.len() as f64;
    if share > 0.5 {
        return Err("more than half of the picture is ink; name the colour of the contours".into());
    }
    go(200, "Reading the numbers")?;
    let longest = (stroke * 24.0 + 24.0).min(160.0) as i32;
    let written = ink::small_pieces(&faint, longest);
    let numbers: Vec<Number> = digits::numbers(&faint, &written, stroke)
        .into_iter()
        .filter(Number::is_writing)
        .collect();
    for number in &numbers {
        number.erase(&mut mask, &written);
    }
    drop((faint, written));
    let pieces = ink::small_pieces(&mask, longest);
    let speck = (stroke * stroke * 2.0).max(6.0);
    for piece in &pieces {
        if (piece.pixels.len() as f64) < speck {
            for index in &piece.pixels {
                mask.on[*index as usize] = 0;
            }
        }
    }
    drop(pieces);
    go(300, "Following the lines")?;
    ink::thin(&mut mask);
    let widest = numbers
        .iter()
        .map(|number| number.size * 4.2)
        .fold(stroke * 8.0 + 4.0, f64::max);
    let rules = trace::Rules {
        stroke,
        gap: ask.gap.unwrap_or(widest),
    };
    let mut lines: Vec<Line> = trace::lines(&mask, rules)
        .into_iter()
        .filter(|path| path.pixels.len() as f64 > stroke * 3.0 + 3.0)
        .map(|path| Line {
            places: scaled(&path.pixels),
            closed: path.closed,
            unfinished: path.unfinished,
            gaps: scaled(&path.gaps),
        })
        .collect();
    go(550, "Checking for crossings")?;
    let tidied = tidy::untangle(&mut lines);
    tidy::simplify(&mut lines, ask.detail.clamp(0.0, 4.0) * PARTS as f64);
    let crossings = tidy::clashes(&lines).len();
    go(750, "Finding the heights")?;
    let mut labels = place_labels(ask, &lines, &numbers, stroke);
    let size = (
        (mask.width as i64 - 1) * PARTS,
        (mask.height as i64 - 1) * PARTS,
    );
    let (heights, refused) = Nest::of(&lines, size).heights(&labels.known);
    for index in refused {
        labels.placed[labels.from[index]].state = State::Contradicts;
    }
    for (index, line) in lines.iter_mut().enumerate() {
        line.unfinished =
            !line.closed && heights[index].basis == Basis::Undecided && line.unfinished;
    }
    go(850, "Rebuilding the ground")?;
    let mut map = Map {
        width: mask.width,
        height: mask.height,
        stroke,
        lines,
        heights,
        base: labels.base,
        interval: ask.interval,
        labels: labels.placed,
        tidied,
        crossings,
        grid: None,
        frame: ask.frame.unwrap_or(Frame {
            left: 0.0,
            top: mask.height as f64,
            pixel: 1.0,
        }),
    };
    let known: Vec<(&Line, f32)> = map
        .lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| Some((line, map.height_of(index)? as f32)))
        .collect();
    let usual = (map.width.max(map.height) as f64 / 600.0).max(1.0);
    let least = map.width.max(map.height) as f64 / 2_000.0;
    let cell = ask.cell.unwrap_or(usual).max(least).max(0.5);
    map.grid = ground::rebuild(&known, map.width, map.height, cell);
    go(950, "Writing the files")?;
    Ok(map)
}

fn scaled(pixels: &[(i32, i32)]) -> Vec<tidy::Place> {
    pixels
        .iter()
        .map(|(x, y)| (i64::from(*x) * PARTS, i64::from(*y) * PARTS))
        .collect()
}
