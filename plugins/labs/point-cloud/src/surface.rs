//! Lays points evenly on the triangles of a mesh.

use crate::{Point, Problem};

/// Meshes with more corners than this look closed without more points.
pub const MOST_CORNERS: u64 = 2_000_000;
const LEAST_LAID: u64 = 400_000;
const MOST_LAID: u64 = 3_000_000;

/// The corner of a triangle, close to the first corner of the mesh.
#[derive(Debug, Clone, Copy)]
struct Corner {
    at: [f32; 3],
    colour: [u8; 3],
    class: u8,
    intensity: u16,
}

/// The corners of a mesh, and what is known about its triangles.
#[derive(Debug, Default)]
pub struct Surface {
    corners: Vec<Corner>,
    origin: [f64; 3],
    pub triangles: u64,
    pub laid: u64,
    area: f64,
}

/// Goes through the triangles and says how much area lies behind.
#[derive(Debug, Default)]
pub struct Walked {
    area: f64,
    next: u64,
}

fn between(from: [f32; 3], to: [f32; 3]) -> [f64; 3] {
    [0, 1, 2].map(|axis| f64::from(to[axis]) - f64::from(from[axis]))
}

impl Surface {
    pub fn add_corner(&mut self, point: &Point) {
        if self.corners.is_empty() {
            self.origin = point
                .at
                .map(|value| if value.is_finite() { value } else { 0.0 });
        }
        self.corners.push(Corner {
            at: [0, 1, 2].map(|axis| (point.at[axis] - self.origin[axis]) as f32),
            colour: point.colour,
            class: point.class,
            intensity: point.intensity,
        });
    }

    fn corners(&self, triangle: [u32; 3]) -> Result<[Corner; 3], Problem> {
        let mut found = [Corner {
            at: [0.0; 3],
            colour: [0; 3],
            class: 0,
            intensity: 0,
        }; 3];
        for (corner, index) in found.iter_mut().zip(triangle) {
            *corner = *self.corners.get(index as usize).ok_or(Problem::Damaged(
                "a triangle has a corner that does not exist",
            ))?;
        }
        Ok(found)
    }

    /// Area of a triangle. One without a place has none.
    fn area_of(corners: &[Corner; 3]) -> f64 {
        let a = between(corners[0].at, corners[1].at);
        let b = between(corners[0].at, corners[2].at);
        let cross = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let area = cross.iter().map(|value| value * value).sum::<f64>().sqrt() / 2.0;
        if area.is_finite() {
            area
        } else {
            0.0
        }
    }

    pub fn measure(&mut self, triangle: [u32; 3]) -> Result<(), Problem> {
        self.area += Self::area_of(&self.corners(triangle)?);
        self.triangles += 1;
        Ok(())
    }

    pub fn measured(&mut self) {
        let wanted = 3 * self.corners.len() as u64;
        self.laid = if self.area > 0.0 {
            wanted.clamp(LEAST_LAID, MOST_LAID)
        } else {
            0
        };
    }

    /// Hands over the points that belong on one triangle.
    pub fn lay(
        &self,
        walked: &mut Walked,
        triangle: [u32; 3],
        each: &mut dyn FnMut(Point) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        let corners = self.corners(triangle)?;
        walked.area += Self::area_of(&corners);
        let until = (walked.area / self.area * self.laid as f64).round() as u64;
        while walked.next < until.min(self.laid) {
            let turn = walked.next as f64;
            let (mut u, mut v) = (
                (0.5 + turn * 0.754_877_666_246_692_8).fract(),
                (0.5 + turn * 0.569_840_290_998_053_2).fract(),
            );
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            let parts = [1.0 - u - v, u, v];
            let mix = |value: &dyn Fn(&Corner) -> f64| -> f64 {
                corners
                    .iter()
                    .zip(parts)
                    .map(|(corner, part)| value(corner) * part)
                    .sum()
            };
            each(Point {
                at: [0, 1, 2]
                    .map(|axis| self.origin[axis] + mix(&|corner| f64::from(corner.at[axis]))),
                colour: [0, 1, 2]
                    .map(|part| mix(&|corner| f64::from(corner.colour[part])).round() as u8),
                intensity: mix(&|corner| f64::from(corner.intensity)).round() as u16,
                class: corners[0].class,
            })?;
            walked.next += 1;
        }
        Ok(())
    }
}
