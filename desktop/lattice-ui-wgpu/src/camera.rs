//! Where the person looks from.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

pub type Vector = [f32; 3];

const NEAR: f32 = 0.1;
const FAR: f32 = 200.0;
/// The angle from the top of the picture to its bottom.
const OPENING: f32 = FRAC_PI_4;
const STEEPEST: f32 = FRAC_PI_2 - 0.05;
const CLOSEST: f32 = 2.0;
const FARTHEST: f32 = 60.0;

/// Looks at the origin from a sphere around it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.6,
            pitch: 0.35,
            distance: 16.0,
        }
    }
}

/// The directions of the picture in the scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub right: Vector,
    pub up: Vector,
    pub back: Vector,
}

/// A point of the scene in the picture, from -1 to 1 with y up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Seen {
    pub x: f32,
    pub y: f32,
    pub far: f32,
}

pub(crate) fn dot(a: Vector, b: Vector) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// How many halves of the height one unit takes at distance one.
pub(crate) fn focal() -> f32 {
    1.0 / (OPENING / 2.0).tan()
}

impl Camera {
    #[must_use]
    pub fn turned(self, yaw: f32, pitch: f32) -> Self {
        Self {
            yaw: self.yaw + yaw,
            pitch: (self.pitch + pitch).clamp(-STEEPEST, STEEPEST),
            ..self
        }
    }

    /// Comes closer with positive `steps`.
    #[must_use]
    pub fn nearer(self, steps: f32) -> Self {
        Self {
            distance: (self.distance * 0.9_f32.powf(steps)).clamp(CLOSEST, FARTHEST),
            ..self
        }
    }

    pub(crate) fn frame(self) -> Frame {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        Frame {
            right: [cos_yaw, 0.0, -sin_yaw],
            up: [-sin_pitch * sin_yaw, cos_pitch, -sin_pitch * cos_yaw],
            back: [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw],
        }
    }

    /// The matrix from the scene to the clip space of wgpu, column by column.
    pub(crate) fn matrix(self, aspect: f32) -> [[f32; 4]; 4] {
        let Frame { right, up, back } = self.frame();
        let (wide, high) = (focal() / aspect, focal());
        let depth = FAR / (NEAR - FAR);
        let column = |axis: usize| {
            [
                wide * right[axis],
                high * up[axis],
                depth * back[axis],
                -back[axis],
            ]
        };
        [
            column(0),
            column(1),
            column(2),
            [0.0, 0.0, depth * (NEAR - self.distance), self.distance],
        ]
    }

    /// The same on the processor. Nothing when the point is behind the person.
    pub(crate) fn see(self, point: Vector, aspect: f32) -> Option<Seen> {
        let Frame { right, up, back } = self.frame();
        let far = self.distance - dot(back, point);
        (far > NEAR).then(|| Seen {
            x: focal() / aspect * dot(right, point) / far,
            y: focal() * dot(up, point) / far,
            far,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(matrix: [[f32; 4]; 4], point: Vector) -> [f32; 4] {
        let point = [point[0], point[1], point[2], 1.0];
        std::array::from_fn(|row| {
            (0..4)
                .map(|column| matrix[column][row] * point[column])
                .sum()
        })
    }

    #[test]
    fn the_processor_sees_what_the_shader_sees() {
        let camera = Camera::default().turned(1.1, -0.4).nearer(3.0);
        for point in [[0.0; 3], [1.0, 2.0, -3.0], [-4.0, 0.5, 2.0]] {
            let [x, y, z, w] = apply(camera.matrix(1.6), point);
            let seen = camera.see(point, 1.6).unwrap();
            assert!((x / w - seen.x).abs() < 1e-4 && (y / w - seen.y).abs() < 1e-4);
            assert!((w - seen.far).abs() < 1e-3);
            assert!((0.0..=1.0).contains(&(z / w)));
        }
    }

    #[test]
    fn depth_grows_from_near_to_far() {
        let camera = Camera {
            yaw: 0.0,
            pitch: 0.0,
            distance: 10.0,
        };
        let depth = |z: f32| {
            let [_, _, z, w] = apply(camera.matrix(1.0), [0.0, 0.0, z]);
            z / w
        };
        assert!(depth(10.0 - NEAR).abs() < 1e-4);
        assert!((depth(10.0 - FAR) - 1.0).abs() < 1e-4);
        assert!(depth(5.0) < depth(0.0));
        assert_eq!(camera.see([0.0, 0.0, 11.0], 1.0), None);
    }

    #[test]
    fn nobody_turns_over_the_top_or_through_the_middle() {
        let camera = Camera::default().turned(0.0, 9.0).nearer(99.0);
        assert!(camera.pitch < FRAC_PI_2 && camera.distance >= CLOSEST);
        assert!(camera.nearer(-99.0).distance <= FARTHEST);
    }
}
