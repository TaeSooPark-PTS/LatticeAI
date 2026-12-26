//! Where each pixel of one picture lies in another one.
//!
//! Small squares are followed from a rough picture to the fine one, as in "Fast Optical Flow using
//! Dense Inverse Search" by Kroeger and others. Squares also try what their neighbors found.

use crate::plane::{hands, Plane, Size};

pub type Step = [f32; 2];

const PATCH: usize = 8;
const STRIDE: usize = 4;
const ROUNDS: usize = 10;
const SMALLEST: usize = 40;
const PIXELS: f32 = (PATCH * PATCH) as f32;

/// A picture in several sizes, the finest one first.
pub fn sizes(gray: Plane) -> Vec<Plane> {
    let mut all = vec![gray];
    while let Some(last) = all.last() {
        if last.size.0.min(last.size.1) < SMALLEST {
            break;
        }
        let next = last.half();
        all.push(next);
    }
    all
}

/// Steps from each pixel of `from` to its place in `to`. With a first guess only the finest picture
/// is looked at.
pub fn flow(from: &[Plane], to: &[Plane], guess: Option<Vec<Step>>) -> Vec<Step> {
    if let Some(guess) = guess {
        return level(&from[0], &to[0], &guess);
    }
    let mut found: Option<(Size, Vec<Step>)> = None;
    for (from, to) in from.iter().zip(to).rev() {
        let guess = found.map_or_else(
            || vec![[0.0; 2]; from.data.len()],
            |(size, steps)| doubled(&steps, size, from.size),
        );
        found = Some((from.size, level(from, to, &guess)));
    }
    found.map(|(_, steps)| steps).unwrap_or_default()
}

fn doubled(steps: &[Step], small: Size, size: Size) -> Vec<Step> {
    (0..size.1)
        .flat_map(|y| {
            let row = (y / 2).min(small.1 - 1) * small.0;
            (0..size.0).map(move |x| steps[row + (x / 2).min(small.0 - 1)].map(|step| 2.0 * step))
        })
        .collect()
}

/// Beginnings of the squares along one side.
fn starts(length: usize) -> Vec<usize> {
    let last = length.saturating_sub(PATCH);
    let mut all: Vec<usize> = (0..last).step_by(STRIDE).collect();
    all.push(last);
    all
}

/// A square between the pixels of a picture.
fn seen(plane: &Plane, left: f32, top: f32) -> [f32; PATCH * PATCH] {
    let (width, height) = plane.size;
    let inside = left >= 0.0
        && top >= 0.0
        && left + (PATCH as f32) < width as f32
        && top + (PATCH as f32) < height as f32;
    if !inside {
        return std::array::from_fn(|at| {
            plane.at(left + (at % PATCH) as f32, top + (at / PATCH) as f32)
        });
    }
    let (x, y) = (left as usize, top as usize);
    let (right, low) = (left - x as f32, top - y as f32);
    let shares = [
        (1.0 - right) * (1.0 - low),
        right * (1.0 - low),
        (1.0 - right) * low,
        right * low,
    ];
    let mut out = [0.0; PATCH * PATCH];
    for (row, out) in out.as_chunks_mut::<PATCH>().0.iter_mut().enumerate() {
        let from = (y + row) * width + x;
        let upper = &plane.data[from..=from + PATCH];
        let lower = &plane.data[from + width..=from + width + PATCH];
        for (at, out) in out.iter_mut().enumerate() {
            *out = shares[0] * upper[at]
                + shares[1] * upper[at + 1]
                + shares[2] * lower[at]
                + shares[3] * lower[at + 1];
        }
    }
    out
}

struct Patch {
    values: [f32; PATCH * PATCH],
    slopes: [[f32; 2]; PATCH * PATCH],
    /// Inverse of how the difference bends: xx, xy, yy.
    bend: [f32; 3],
}

impl Patch {
    fn of(plane: &Plane, left: usize, top: usize) -> Self {
        let (width, height) = plane.size;
        let value = |x: usize, y: usize| plane.data[y.min(height - 1) * width + x.min(width - 1)];
        let mut values = [0.0; PATCH * PATCH];
        let mut slopes = [[0.0; 2]; PATCH * PATCH];
        for (at, (value_here, slope)) in values.iter_mut().zip(&mut slopes).enumerate() {
            let (x, y) = (left + at % PATCH, top + at / PATCH);
            *value_here = value(x, y);
            *slope = [
                (value(x + 1, y) - value(x.saturating_sub(1), y)) / 2.0,
                (value(x, y + 1) - value(x, y.saturating_sub(1))) / 2.0,
            ];
        }
        let mean = values.iter().sum::<f32>() / PIXELS;
        values.iter_mut().for_each(|value| *value -= mean);
        let middle = [0, 1].map(|side| slopes.iter().map(|s| s[side]).sum::<f32>() / PIXELS);
        let mut sums = [PIXELS, 0.0, PIXELS];
        for slope in &mut slopes {
            slope[0] -= middle[0];
            slope[1] -= middle[1];
            sums[0] += slope[0] * slope[0];
            sums[1] += slope[0] * slope[1];
            sums[2] += slope[1] * slope[1];
        }
        let size = sums[0] * sums[2] - sums[1] * sums[1];
        Self {
            values,
            slopes,
            bend: [sums[2] / size, -sums[1] / size, sums[0] / size],
        }
    }

    /// Difference of each pixel at a place in the other picture, brightness as a whole aside.
    fn apart(&self, to: &Plane, left: f32, top: f32) -> ([f32; PATCH * PATCH], f32) {
        let mut apart = seen(to, left, top);
        for (apart, value) in apart.iter_mut().zip(&self.values) {
            *apart -= value;
        }
        let mean = apart.iter().sum::<f32>() / PIXELS;
        let mut sum = 0.0;
        for value in &mut apart {
            *value -= mean;
            sum += value.abs();
        }
        (apart, sum)
    }

    fn follow(&self, to: &Plane, left: usize, top: usize, guesses: &[Step]) -> Step {
        let (x, y) = (left as f32, top as f32);
        let mut best = ([0.0; 2], f32::INFINITY);
        for guess in guesses {
            let sum = self.apart(to, x + guess[0], y + guess[1]).1;
            if sum < best.1 {
                best = (*guess, sum);
            }
        }
        let (start, mut step) = (best.0, best.0);
        for _ in 0..ROUNDS {
            let (apart, sum) = self.apart(to, x + step[0], y + step[1]);
            if sum < best.1 {
                best = (step, sum);
            }
            let mut pull = [0.0; 2];
            for (apart, slope) in apart.iter().zip(&self.slopes) {
                pull[0] += apart * slope[0];
                pull[1] += apart * slope[1];
            }
            let more = [
                self.bend[0] * pull[0] + self.bend[1] * pull[1],
                self.bend[1] * pull[0] + self.bend[2] * pull[1],
            ];
            step = [step[0] - more[0], step[1] - more[1]];
            let far = (step[0] - start[0]).abs().max((step[1] - start[1]).abs());
            if far > PATCH as f32 || more[0].abs().max(more[1].abs()) < 0.02 {
                break;
            }
        }
        let sum = self.apart(to, x + step[0], y + step[1]).1;
        if sum < best.1 {
            step
        } else {
            best.0
        }
    }
}

fn level(from: &Plane, to: &Plane, guess: &[Step]) -> Vec<Step> {
    let (width, height) = from.size;
    let (columns, rows) = (starts(width), starts(height));
    let strip = rows.len().div_ceil(hands());
    let mut squares = vec![[0.0_f32; 2]; columns.len() * rows.len()];
    std::thread::scope(|scope| {
        for (rows, squares) in rows
            .chunks(strip)
            .zip(squares.chunks_mut(strip * columns.len()))
        {
            let columns = &columns;
            scope.spawn(move || strip_of(from, to, guess, (columns, rows), squares));
        }
    });
    spread(from, to, &squares, (&columns, &rows))
}

fn strip_of(
    from: &Plane,
    to: &Plane,
    guess: &[Step],
    (columns, rows): (&[usize], &[usize]),
    squares: &mut [Step],
) {
    let (width, height) = from.size;
    let across = columns.len();
    let patches: Vec<Patch> = rows
        .iter()
        .flat_map(|top| columns.iter().map(move |left| Patch::of(from, *left, *top)))
        .collect();
    for (at, patch) in patches.iter().enumerate() {
        let (left, top) = (columns[at % across], rows[at / across]);
        let middle = (top + PATCH / 2).min(height - 1) * width + (left + PATCH / 2).min(width - 1);
        let mut guesses = vec![guess[middle]];
        if at % across > 0 {
            guesses.push(squares[at - 1]);
        }
        if at >= across {
            guesses.push(squares[at - across]);
        }
        squares[at] = patch.follow(to, left, top, &guesses);
    }
    for (at, patch) in patches.iter().enumerate().rev() {
        let mut guesses = vec![squares[at]];
        if at % across + 1 < across {
            guesses.push(squares[at + 1]);
        }
        if at + across < squares.len() {
            guesses.push(squares[at + across]);
        }
        if guesses[1..].iter().any(|guess| {
            (guess[0] - squares[at][0]).abs() + (guess[1] - squares[at][1]).abs() > 0.5
        }) {
            squares[at] = patch.follow(to, columns[at % across], rows[at / across], &guesses);
        }
    }
}

/// Mixes the squares over each pixel. Those that fit it better count for more.
fn spread(from: &Plane, to: &Plane, squares: &[Step], places: (&[usize], &[usize])) -> Vec<Step> {
    let (width, height) = from.size;
    let (columns, rows) = places;
    let mut sums = vec![[0.0_f32; 3]; width * height];
    for (at, step) in squares.iter().enumerate() {
        let (left, top) = (columns[at % columns.len()], rows[at / columns.len()]);
        for y in top..(top + PATCH).min(height) {
            for x in left..(left + PATCH).min(width) {
                let apart =
                    to.at(x as f32 + step[0], y as f32 + step[1]) - from.data[y * width + x];
                let weight = 1.0 / (apart * apart).max(1.0);
                let sum = &mut sums[y * width + x];
                sum[0] += weight * step[0];
                sum[1] += weight * step[1];
                sum[2] += weight;
            }
        }
    }
    sums.iter()
        .map(|[x, y, weight]| [x / weight, y / weight])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waves(size: Size, shift: Step) -> Plane {
        let data = (0..size.0 * size.1)
            .map(|at| {
                let x = (at % size.0) as f32 - shift[0];
                let y = (at / size.0) as f32 - shift[1];
                128.0
                    + 40.0 * (x / 5.0).sin() * (y / 7.0).cos()
                    + 40.0 * ((x + 2.0 * y) / 23.0).sin()
            })
            .collect();
        Plane { size, data }
    }

    #[test]
    fn a_moved_picture_is_followed() {
        let (from, to) = (waves((160, 96), [0.0; 2]), waves((160, 96), [6.5, -3.25]));
        let steps = flow(&sizes(from), &sizes(to), None);
        let mut far = 0.0_f32;
        for y in 16..80 {
            for x in 16..144 {
                let [right, down] = steps[y * 160 + x];
                far = far.max((right - 6.5).abs().max((down + 3.25).abs()));
            }
        }
        assert!(far < 0.1, "{far}");
    }
}
