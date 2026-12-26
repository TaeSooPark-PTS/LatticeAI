//! Fine edges: how much of the subject is in each pixel, and its own color there.
//!
//! The shares follow "A Closed-Form Solution to Natural Image Matting" by Levin and others: in
//! every small window they depend on the colors along one line. Colors are taken apart as in
//! "Approximate Fast Foreground Colour Estimation" by Forte.

use crate::plane::{grown, shrunk, Size};
use crate::solve::conjugate;

/// Keeps windows of a single color solvable.
const FLAT: f64 = 1e-6;
const CLOSE: f64 = 1e-4;

/// One window of nine pixels: its middle color, and the inverse of how its colors spread.
struct Window {
    at: usize,
    mean: [f64; 3],
    spread: [f64; 6],
}

fn color(rgb: &[u8], at: usize) -> [f64; 3] {
    [0, 1, 2].map(|channel| f64::from(rgb[3 * at + channel]) / 255.0)
}

fn around(at: usize, width: usize) -> [usize; 9] {
    std::array::from_fn(|n| at + n / 3 * width + n % 3 - width - 1)
}

fn through([xx, xy, xz, yy, yz, zz]: [f64; 6], [x, y, z]: [f64; 3]) -> [f64; 3] {
    [
        xx * x + xy * y + xz * z,
        xy * x + yy * y + yz * z,
        xz * x + yz * y + zz * z,
    ]
}

impl Window {
    fn of(rgb: &[u8], at: usize, width: usize) -> Self {
        let colors = around(at, width).map(|at| color(rgb, at));
        let mean = [0, 1, 2].map(|c| colors.iter().map(|color| color[c]).sum::<f64>() / 9.0);
        let sum = |a: usize, b: usize| {
            let sum: f64 = colors
                .iter()
                .map(|c| (c[a] - mean[a]) * (c[b] - mean[b]))
                .sum();
            sum / 9.0 + if a == b { FLAT / 9.0 } else { 0.0 }
        };
        let [xx, xy, xz, yy, yz, zz] =
            [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)].map(|(a, b)| sum(a, b));
        let first = [yy * zz - yz * yz, xz * yz - xy * zz, xy * yz - xz * yy];
        let size = xx * first[0] + xy * first[1] + xz * first[2];
        let spread = [
            first[0],
            first[1],
            first[2],
            xx * zz - xz * xz,
            xy * xz - xx * yz,
            xx * yy - xy * xy,
        ]
        .map(|value| value / size);
        Self { at, mean, spread }
    }
}

/// Finds the shares of all unknown pixels. `known` holds the others, `wish` is a first guess for
/// the unknown ones, which they follow a little (`pull`).
pub fn shares(
    rgb: &[u8],
    size: Size,
    unknown: &[bool],
    values: &mut [f32],
    pull: f64,
    most: usize,
) -> usize {
    let (width, height) = size;
    let places: Vec<usize> = (0..unknown.len()).filter(|at| unknown[*at]).collect();
    if places.is_empty() || width < 3 || height < 3 {
        return 0;
    }
    let near = grown(unknown, size, 1);
    let windows: Vec<Window> = (1..height - 1)
        .flat_map(|y| (1..width - 1).map(move |x| y * width + x))
        .filter(|at| near[*at])
        .map(|at| Window::of(rgb, at, width))
        .collect();
    let mut number = vec![0_u32; unknown.len()];
    let mut all = places.clone();
    for window in &windows {
        for at in around(window.at, width) {
            if !unknown[at] && number[at] == 0 {
                number[at] = all.len() as u32;
                all.push(at);
            }
        }
    }
    for (index, at) in places.iter().enumerate() {
        number[*at] = index as u32;
    }
    let open = places.len();
    let colors: Vec<[f64; 3]> = all.iter().map(|at| color(rgb, *at)).collect();
    let members: Vec<[u32; 9]> = windows
        .iter()
        .map(|window| around(window.at, width).map(|at| number[at]))
        .collect();
    let multiply = |x: &dyn Fn(usize) -> f64, out: &mut [f64]| {
        for (window, members) in windows.iter().zip(&members) {
            let values = members.map(|member| x(member as usize));
            let mean = values.iter().sum::<f64>() / 9.0;
            let mut lean = [0.0; 3];
            for (value, member) in values.iter().zip(members) {
                let color = colors[*member as usize];
                for channel in 0..3 {
                    lean[channel] += (value - mean) * (color[channel] - window.mean[channel]) / 9.0;
                }
            }
            let line = through(window.spread, lean);
            for (value, member) in values.iter().zip(members) {
                let member = *member as usize;
                if member < open {
                    let color = colors[member];
                    let along: f64 = (0..3).map(|c| line[c] * (color[c] - window.mean[c])).sum();
                    out[member] += value - mean - along;
                }
            }
        }
    };
    let mut diagonal = vec![pull; open];
    for (window, members) in windows.iter().zip(&members) {
        for member in members.iter().map(|member| *member as usize) {
            if member < open {
                let apart = [0, 1, 2].map(|c| colors[member][c] - window.mean[c]);
                let far = through(window.spread, apart);
                let own: f64 = apart.iter().zip(far).map(|(a, b)| a * b).sum();
                diagonal[member] += 1.0 - (1.0 + own) / 9.0;
            }
        }
    }
    let mut x: Vec<f64> = places.iter().map(|at| f64::from(values[*at])).collect();
    let mut right = vec![0.0; open];
    multiply(
        &|member| {
            if member < open {
                0.0
            } else {
                -f64::from(values[all[member]])
            }
        },
        &mut right,
    );
    for (right, x) in right.iter_mut().zip(&x) {
        *right += pull * x;
    }
    let steps = conjugate(
        |x, out| {
            for (out, x) in out.iter_mut().zip(x) {
                *out = pull * x;
            }
            multiply(&|member| x.get(member).copied().unwrap_or(0.0), out);
        },
        &diagonal,
        &right,
        &mut x,
        CLOSE,
        most,
    );
    for (at, x) in places.iter().zip(x) {
        values[*at] = (x as f32).clamp(0.0, 1.0);
    }
    steps
}

/// The outline of a small picture, taken to a large one.
pub struct Outline<'a> {
    pub size: Size,
    pub soft: &'a [f32],
    /// How far from the outline fine hair may reach, in small pixels.
    pub margin: usize,
}

impl Outline<'_> {
    /// Shares in a picture of any size.
    pub fn fine(&self, rgb: &[u8], size: Size) -> Vec<f32> {
        let marks: Vec<bool> = self.soft.iter().map(|share| *share > 0.5).collect();
        let outer = grown(&marks, self.size, self.margin);
        let inner = shrunk(&marks, self.size, self.margin);
        let small = crate::plane::Plane {
            size: self.size,
            data: self.soft.to_vec(),
        };
        let scale = [
            self.size.0 as f32 / size.0 as f32,
            self.size.1 as f32 / size.1 as f32,
        ];
        let mut unknown = Vec::with_capacity(size.0 * size.1);
        let mut values = Vec::with_capacity(size.0 * size.1);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let (x, y) = ((x as f32 + 0.5) * scale[0], (y as f32 + 0.5) * scale[1]);
                let at = (y as usize).min(self.size.1 - 1) * self.size.0
                    + (x as usize).min(self.size.0 - 1);
                let open = outer[at] && !inner[at];
                unknown.push(open);
                values.push(if open {
                    let share = small.at(x - 0.5, y - 0.5);
                    ((share - 0.5) * 2.0 + 0.5).clamp(0.0, 1.0)
                } else {
                    f32::from(u8::from(inner[at]))
                });
            }
        }
        shares(rgb, size, &unknown, &mut values, 1e-3, 250);
        values
    }
}

/// Colors of the subject alone, where the background shines through.
pub fn own_colors(rgb: &[u8], size: Size, shares: &[f32]) -> Vec<u8> {
    let mut colors: Vec<f32> = rgb.iter().map(|value| f32::from(*value)).collect();
    let mixed: Vec<bool> = shares
        .iter()
        .map(|share| *share > 0.0 && *share < 1.0)
        .collect();
    if !mixed.iter().any(|mixed| *mixed) {
        return rgb.to_vec();
    }
    let mut behind = colors.clone();
    for reach in [size.0.max(size.1) / 60 + 2, 2] {
        let whole = crate::plane::blurred(shares, size, reach);
        for channel in 0..3 {
            let part = |colors: &[f32], weigh: &dyn Fn(f32) -> f32| {
                let plane: Vec<f32> = shares
                    .iter()
                    .enumerate()
                    .map(|(at, share)| colors[3 * at + channel] * weigh(*share))
                    .collect();
                crate::plane::blurred(&plane, size, reach)
            };
            let front = part(&colors, &|share| share);
            let back = part(&behind, &|share| 1.0 - share);
            for at in (0..shares.len()).filter(|at| mixed[*at]) {
                let share = shares[at];
                let front = front[at] / (whole[at] + 1e-5);
                let back = back[at] / (1.0 - whole[at] + 1e-5);
                let rest = f32::from(rgb[3 * at + channel]) - share * front - (1.0 - share) * back;
                colors[3 * at + channel] = (front + share * rest).clamp(0.0, 255.0);
                behind[3 * at + channel] = (back + (1.0 - share) * rest).clamp(0.0, 255.0);
            }
        }
    }
    colors.iter().map(|value| value.round() as u8).collect()
}
