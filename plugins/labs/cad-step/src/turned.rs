//! Bodies made of outlines that turn around an axis, as on a lathe. The first number of a place
//! is the distance from the axis, the second the height along it.

use std::collections::HashMap;

use crate::mesh::{Cell, Mesh, Patch, Side};
use crate::plane::{distance, Curve, Plane, Track, NEAR};
use crate::solid::{Curve as Edge, Frame, Point, Surface};
use crate::stacked::{Filled, Region};

const UP: Point = [0.0, 0.0, 1.0];

struct Builder<'a> {
    plane: &'a Plane,
    mesh: Mesh,
    corners: HashMap<(usize, usize), usize>,
    /// Cells of the drawing on both sides of the axis, and half circles around it.
    drawn: HashMap<(usize, usize), usize>,
    around: HashMap<(usize, usize), usize>,
}

/// The drawing lies at angle 0 and once more at half a turn.
fn sign(half: usize) -> f64 {
    if half == 0 {
        1.0
    } else {
        -1.0
    }
}

impl Builder<'_> {
    fn on_axis(&self, place: usize) -> bool {
        self.plane.places[place][0].abs() <= 2.0 * NEAR
    }

    fn corner(&mut self, place: usize, half: usize) -> usize {
        let [radius, height] = self.plane.places[place];
        let (half, radius) = if self.on_axis(place) {
            (0, 0.0)
        } else {
            (half, radius)
        };
        let corners = &mut self.mesh.corners;
        *self.corners.entry((place, half)).or_insert_with(|| {
            corners.push([radius * sign(half), 0.0, height]);
            corners.len() - 1
        })
    }

    fn drawn(&mut self, side: usize, half: usize, stays: bool) -> (usize, bool) {
        let edge = self.plane.edges[side / 2];
        let forward = side.is_multiple_of(2);
        if let Some(cell) = self.drawn.get(&(side / 2, half)) {
            return (*cell, forward);
        }
        let circle = match edge.curve {
            Curve::Line { .. } => None,
            Curve::Arc { center, .. } => {
                let own = sign(half);
                let place = [center[0] * own, 0.0, center[1]];
                let frame = Frame::new(place, [0.0, -own, 0.0], [own, 0.0, 0.0]);
                Some((frame, distance(center, edge.curve.ends().0)))
            }
        };
        let kept = |place: usize| circle.is_some() && self.plane.kept[place];
        let cell = Cell {
            holds: [kept(edge.from), kept(edge.to)],
            ends: [self.corner(edge.from, half), self.corner(edge.to, half)],
            circle,
            track: self.plane.tracks.len() * half + edge.track,
            stays,
        };
        self.mesh.cells.push(cell);
        self.drawn
            .insert((side / 2, half), self.mesh.cells.len() - 1);
        (self.mesh.cells.len() - 1, forward)
    }

    fn around(&mut self, place: usize, half: usize) -> Option<usize> {
        if self.on_axis(place) {
            return None;
        }
        if let Some(cell) = self.around.get(&(place, half)) {
            return Some(*cell);
        }
        let [radius, height] = self.plane.places[place];
        let frame = Frame::new([0.0, 0.0, height], UP, [1.0, 0.0, 0.0]);
        let ends = [self.corner(place, half), self.corner(place, 1 - half)];
        self.mesh.cells.push(Cell {
            ends,
            circle: Some((frame, radius)),
            track: self.plane.tracks.len() * 2 + place,
            stays: self.plane.kept[place],
            holds: [true; 2],
        });
        self.around.insert((place, half), self.mesh.cells.len() - 1);
        Some(self.mesh.cells.len() - 1)
    }
}

/// The surface that a side of the drawing makes, with whether it points away from the material.
fn surface(plane: &Plane, side: usize) -> (Surface, bool) {
    let (from, to) = plane.side(side).ends();
    let rises = to[1] > from[1];
    let at = |height: f64| Frame::new([0.0, 0.0, height], UP, [1.0, 0.0, 0.0]);
    let forward = side.is_multiple_of(2);
    match plane.tracks[plane.edges[side / 2].track] {
        Track::Line { place, way } if way[0].abs() < 1e-9 => {
            let radius = place[0];
            (
                Surface::Cylinder {
                    frame: at(0.0),
                    radius,
                },
                rises,
            )
        }
        Track::Line { place, way } if way[1].abs() < 1e-9 => {
            let up = if to[0] > from[0] { -1.0 } else { 1.0 };
            let frame = Frame::new([0.0, 0.0, place[1]], [0.0, 0.0, up], [1.0, 0.0, 0.0]);
            (Surface::Plane(frame), true)
        }
        Track::Line { way, .. } => {
            let widest = if from[0] > to[0] { from } else { to };
            let up = if way[0] * way[1] > 0.0 { 1.0 } else { -1.0 };
            let place = [0.0, 0.0, widest[1]];
            let cone = Surface::Cone {
                frame: Frame::new(place, [0.0, 0.0, up], [1.0, 0.0, 0.0]),
                radius: widest[0],
                half: (way[0] / way[1]).abs().atan(),
            };
            (cone, rises)
        }
        Track::Circle { center, radius } if center[0].abs() <= NEAR => {
            let frame = at(center[1]);
            (Surface::Sphere { frame, radius }, forward)
        }
        Track::Circle { center, radius } if center[0] > radius + NEAR => {
            let radii = [center[0], radius];
            let frame = at(center[1]);
            (Surface::Torus { frame, radii }, forward)
        }
        Track::Circle { center, radius } => {
            let place = [center[0], 0.0, center[1]];
            let frame = Frame::new(place, [0.0, -1.0, 0.0], [1.0, 0.0, 0.0]);
            let curve = Edge::Circle { frame, radius };
            let axis = Some(UP);
            let at = [0.0; 3];
            (Surface::Turned { curve, at, axis }, forward)
        }
    }
}

/// Whether a curve comes to the other side of the axis.
fn crosses(curve: &Curve) -> bool {
    let (from, to) = curve.ends();
    let mut places = vec![from, to];
    for step in 1..16 {
        if let Curve::Arc { center, .. } = curve {
            let angle = (from[1] - center[1]).atan2(from[0] - center[0]);
            let angle = angle + curve.sweep() * f64::from(step) / 16.0;
            places.push([center[0] + distance(from, *center) * angle.cos(), 0.0]);
        }
    }
    places.iter().any(|place| place[0] < -NEAR)
}

/// Builds the bodies. `names` gives the name of each feature.
pub fn build(regions: &[Region], names: &[String]) -> Result<(Mesh, Vec<bool>), String> {
    for region in regions {
        if region.outline.iter().any(crosses) {
            let name = &names[region.feature];
            return Err(format!("“{name}” comes to the other side of the axis"));
        }
    }
    let filled = Filled::new(regions, 1, names.len(), |_, _| true)?;
    let (bodies, count) = filled.bodies();
    let plane = &filled.plane;
    let mut builder = Builder {
        plane,
        mesh: Mesh {
            bodies: vec![String::new(); count],
            ..Mesh::default()
        },
        corners: HashMap::new(),
        drawn: HashMap::new(),
        around: HashMap::new(),
    };
    let mut starts = Vec::new();
    for region in regions {
        starts.extend(region.outline.iter().map(|_| region.feature));
    }
    let mut sides: HashMap<(usize, bool), usize> = HashMap::new();
    for side in 0..plane.loops.len() {
        let is = |side: usize| filled.layers[0][plane.loops[side]];
        let (from, to) = (plane.origin(side), plane.target(side));
        let curve = plane.side(side);
        let straight = matches!(curve, Curve::Line { .. });
        if !is(side) || is(side ^ 1) {
            continue;
        }
        if straight && builder.on_axis(from) && builder.on_axis(to) {
            continue;
        }
        let track = plane.edges[side / 2].track;
        let (surface, same) = surface(plane, side);
        let (start, stop) = curve.ends();
        let forward = match plane.tracks[track] {
            Track::Line { way, .. } => {
                (stop[0] - start[0]) * way[0] + (stop[1] - start[1]) * way[1] > 0.0
            }
            Track::Circle { .. } => side.is_multiple_of(2),
        };
        let stays = !matches!(surface, Surface::Plane(_));
        let mesh = &mut builder.mesh;
        let own = *sides.entry((track, forward)).or_insert_with(|| {
            mesh.sides.push(Side {
                surface,
                same,
                name: names[starts[plane.origins[track]]].clone(),
            });
            mesh.sides.len() - 1
        });
        for half in 0..2 {
            let mut path = Vec::new();
            path.extend(builder.around(from, half).map(|cell| (cell, true)));
            path.push(builder.drawn(side, 1 - half, stays));
            path.extend(builder.around(to, half).map(|cell| (cell, false)));
            let back = builder.drawn(side, half, stays);
            path.push((back.0, !back.1));
            builder.mesh.patches.push(Patch {
                surface: own,
                body: bodies[0][plane.loops[side]],
                loops: vec![path],
                volume: curve.turned_volume() / 2.0,
            });
        }
    }
    Ok((builder.mesh, filled.useful))
}
