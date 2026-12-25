//! Bodies made of outlines that rise straight up: every feature fills or clears a height range.

use std::collections::HashMap;

use crate::mesh::{Cell, Groups, Mesh, Patch, Side};
use crate::plane::{winding, Curve, Plane, Track, NEAR};
use crate::solid::{Frame, Surface};

/// An outline that adds or removes material, in the order of the features.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    pub feature: usize,
    pub outline: Vec<Curve>,
    /// Heights between which the outline works. Turned bodies do not use them.
    pub from: f64,
    pub to: f64,
    pub add: bool,
}

/// Which areas of a drawing are filled, and which features changed something.
pub struct Filled {
    pub plane: Plane,
    /// For each closed line the one around its area.
    pub areas: Vec<Option<usize>>,
    /// For each layer whether the area of a closed line is filled.
    pub layers: Vec<Vec<bool>>,
    pub useful: Vec<bool>,
}

impl Filled {
    /// `within` says whether a region works in a layer.
    pub fn new(
        regions: &[Region],
        layers: usize,
        features: usize,
        within: impl Fn(&Region, usize) -> bool,
    ) -> Result<Self, String> {
        let curves: Vec<Curve> = regions.iter().flat_map(|own| own.outline.clone()).collect();
        let plane = Plane::cut(&curves)?;
        let areas = plane.areas_of();
        let mut filled = vec![vec![false; plane.areas.len()]; layers];
        let mut useful = vec![false; features];
        for region in regions {
            for name in (0..plane.areas.len()).filter(|name| areas[*name] == Some(*name)) {
                if winding(&region.outline, plane.samples[name]) == 0 {
                    continue;
                }
                for (layer, filled) in filled.iter_mut().enumerate() {
                    if within(region, layer) && filled[name] != region.add {
                        filled[name] = region.add;
                        useful[region.feature] = true;
                    }
                }
            }
        }
        for filled in &mut filled {
            for (name, area) in areas.iter().enumerate() {
                filled[name] = area.is_some_and(|area| filled[area]);
            }
        }
        Ok(Self {
            plane,
            areas,
            layers: filled,
            useful,
        })
    }

    /// Names the bodies: filled areas that hang together, for each layer and closed line.
    pub fn bodies(&self) -> (Vec<Vec<usize>>, usize) {
        let count = self.areas.len();
        let mut groups = Groups::new(count * self.layers.len());
        for (layer, filled) in self.layers.iter().enumerate() {
            for (name, area) in self.areas.iter().enumerate() {
                if let (true, Some(area)) = (filled[name], area) {
                    groups.join(layer * count + name, layer * count + area);
                }
                if filled[name] && layer > 0 && self.layers[layer - 1][name] {
                    groups.join(layer * count + name, (layer - 1) * count + name);
                }
            }
            for pair in self.plane.loops.as_chunks::<2>().0 {
                if filled[pair[0]] && filled[pair[1]] {
                    groups.join(layer * count + pair[0], layer * count + pair[1]);
                }
            }
        }
        let mut names = HashMap::new();
        let mut bodies = vec![vec![usize::MAX; count]; self.layers.len()];
        for (layer, filled) in self.layers.iter().enumerate() {
            for name in (0..count).filter(|name| filled[*name]) {
                let next = names.len();
                let own = groups.of(layer * count + name);
                bodies[layer][name] = *names.entry(own).or_insert(next);
            }
        }
        (bodies, names.len())
    }
}

struct Builder<'a> {
    plane: &'a Plane,
    levels: &'a [f64],
    mesh: Mesh,
    corners: HashMap<(usize, usize), usize>,
    /// Cells along the drawing by level, and cells going up by layer.
    flat: HashMap<(usize, usize), usize>,
    upright: HashMap<(usize, usize), usize>,
}

impl Builder<'_> {
    fn corner(&mut self, place: usize, level: usize) -> usize {
        let [x, y] = self.plane.places[place];
        let corners = &mut self.mesh.corners;
        *self.corners.entry((place, level)).or_insert_with(|| {
            corners.push([x, y, self.levels[level]]);
            corners.len() - 1
        })
    }

    fn along(&mut self, side: usize, level: usize) -> (usize, bool) {
        let edge = self.plane.edges[side / 2];
        let forward = side.is_multiple_of(2);
        if let Some(cell) = self.flat.get(&(side / 2, level)) {
            return (*cell, forward);
        }
        let ends = [self.corner(edge.from, level), self.corner(edge.to, level)];
        let circle = match edge.curve {
            Curve::Line { .. } => None,
            Curve::Arc { center, .. } => {
                let place = [center[0], center[1], self.levels[level]];
                let frame = Frame::new(place, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
                let radius = match self.plane.tracks[edge.track] {
                    Track::Circle { radius, .. } => radius,
                    Track::Line { .. } => crate::plane::distance(edge.curve.ends().0, center),
                };
                Some((frame, radius))
            }
        };
        let kept = |place: usize| circle.is_some() && self.plane.kept[place];
        let cell = Cell {
            ends,
            circle,
            track: level * self.plane.tracks.len() + edge.track,
            stays: false,
            holds: [kept(edge.from), kept(edge.to)],
        };
        self.mesh.cells.push(cell);
        self.flat
            .insert((side / 2, level), self.mesh.cells.len() - 1);
        (self.mesh.cells.len() - 1, forward)
    }

    fn up(&mut self, place: usize, layer: usize) -> usize {
        if let Some(cell) = self.upright.get(&(place, layer)) {
            return *cell;
        }
        let ends = [self.corner(place, layer), self.corner(place, layer + 1)];
        self.mesh.cells.push(Cell {
            ends,
            circle: None,
            track: self.levels.len() * self.plane.tracks.len() + place,
            stays: self.plane.kept[place],
            holds: [false; 2],
        });
        self.upright
            .insert((place, layer), self.mesh.cells.len() - 1);
        self.mesh.cells.len() - 1
    }
}

/// Builds the bodies. `names` gives the name of each feature.
pub fn build(regions: &[Region], names: &[String]) -> Result<(Mesh, Vec<bool>), String> {
    let mut levels: Vec<f64> = regions.iter().flat_map(|own| [own.from, own.to]).collect();
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|a, b| (*a - *b).abs() <= NEAR);
    let near = |a: f64, b: f64| a <= b + NEAR;
    let filled = Filled::new(
        regions,
        levels.len().max(1) - 1,
        names.len(),
        |own, layer| near(own.from, levels[layer]) && near(levels[layer + 1], own.to),
    )?;
    let (bodies, count) = filled.bodies();
    let plane = &filled.plane;
    let mut builder = Builder {
        plane,
        levels: &levels,
        mesh: Mesh {
            bodies: vec![String::new(); count],
            ..Mesh::default()
        },
        corners: HashMap::new(),
        flat: HashMap::new(),
        upright: HashMap::new(),
    };
    let mut starts = Vec::new();
    for region in regions {
        starts.extend(region.outline.iter().map(|_| region.feature));
    }
    let mut sides: HashMap<(usize, bool, bool), usize> = HashMap::new();
    for layer in 0..filled.layers.len() {
        for side in 0..plane.loops.len() {
            let is = |side: usize| filled.layers[layer][plane.loops[side]];
            if !is(side) || is(side ^ 1) {
                continue;
            }
            let track = plane.edges[side / 2].track;
            let (from, to) = plane.side(side).ends();
            let (forward, surface, same) = match plane.tracks[track] {
                Track::Line { place, way } => {
                    let forward = (to[0] - from[0]) * way[0] + (to[1] - from[1]) * way[1] > 0.0;
                    let sign = if forward { 1.0 } else { -1.0 };
                    let out = [way[1] * sign, -way[0] * sign, 0.0];
                    let frame = Frame::new([place[0], place[1], 0.0], out, [0.0, 0.0, 1.0]);
                    (forward, Surface::Plane(frame), true)
                }
                Track::Circle { center, radius } => {
                    let place = [center[0], center[1], 0.0];
                    let frame = Frame::new(place, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
                    let inside = side.is_multiple_of(2);
                    (inside, Surface::Cylinder { frame, radius }, inside)
                }
            };
            let mesh = &mut builder.mesh;
            let own = *sides.entry((track, forward, false)).or_insert_with(|| {
                mesh.sides.push(Side {
                    surface,
                    same,
                    name: names[starts[plane.origins[track]]].clone(),
                });
                mesh.sides.len() - 1
            });
            let bottom = builder.along(side, layer);
            let top = builder.along(side, layer + 1);
            let (left, right) = (plane.origin(side), plane.target(side));
            let path = vec![
                bottom,
                (builder.up(right, layer), true),
                (top.0, !top.1),
                (builder.up(left, layer), false),
            ];
            builder.mesh.patches.push(Patch {
                surface: own,
                body: bodies[layer][plane.loops[side]],
                loops: vec![path],
                volume: 0.0,
            });
        }
    }
    let mut rings: Vec<Vec<Vec<usize>>> = vec![Vec::new(); plane.areas.len()];
    for ring in plane.rings() {
        if let Some(area) = filled.areas[plane.loops[ring[0]]] {
            rings[area].push(ring);
        }
    }
    for (level, height) in levels.iter().enumerate() {
        for (name, rings) in rings
            .iter()
            .enumerate()
            .filter(|(_, rings)| !rings.is_empty())
        {
            let below = level > 0 && filled.layers[level - 1][name];
            let above = level < filled.layers.len() && filled.layers[level][name];
            if below == above {
                continue;
            }
            let sign = if below { 1.0 } else { -1.0 };
            let feature = regions
                .iter()
                .find(|own| (own.from - height).abs() <= NEAR || (own.to - height).abs() <= NEAR);
            let mesh = &mut builder.mesh;
            let own = *sides.entry((level, below, true)).or_insert_with(|| {
                let frame = Frame::new([0.0, 0.0, *height], [0.0, 0.0, sign], [1.0, 0.0, 0.0]);
                mesh.sides.push(Side {
                    surface: Surface::Plane(frame),
                    same: true,
                    name: feature.map_or(String::new(), |own| names[own.feature].clone()),
                });
                mesh.sides.len() - 1
            });
            let mut loops = Vec::new();
            for ring in rings {
                let path = ring.iter().map(|side| builder.along(*side, level));
                let mut path: Vec<(usize, bool)> = path.collect();
                if above {
                    path.reverse();
                    path.iter_mut().for_each(|turn| turn.1 = !turn.1);
                }
                loops.push(path);
            }
            let area: f64 = rings
                .iter()
                .map(|ring| plane.areas[plane.loops[ring[0]]])
                .sum();
            builder.mesh.patches.push(Patch {
                surface: own,
                body: bodies[if below { level - 1 } else { level }][name],
                loops,
                volume: sign * height * area,
            });
        }
    }
    Ok((builder.mesh, filled.useful))
}
