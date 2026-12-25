//! Joins small patches of a body's outside into faces, edges and corners.

use std::collections::{BTreeMap, HashMap};

use crate::solid::{minus, size, unit};
use crate::solid::{Body, Curve, Edge, Face, Frame, Model, Outline, Path, Point, Shell, Surface};

/// A piece of an edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub ends: [usize; 2],
    /// Circle on which the piece lies, passed against the clock; none for a straight piece.
    pub circle: Option<(Frame, f64)>,
    /// Pieces of the same line or circle have the same track.
    pub track: usize,
    /// Whether the piece stays although the same surface lies on both sides.
    pub stays: bool,
    /// For each end, whether a corner stays there although the line goes on.
    pub holds: [bool; 2],
}

/// A piece of the outside of a body.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub surface: usize,
    pub body: usize,
    /// Closed lines of cells, against the clock when seen from outside, each cell with whether it
    /// is passed from its start to its end.
    pub loops: Vec<Vec<(usize, bool)>>,
    /// Share of the volume that the shell encloses.
    pub volume: f64,
}

/// A surface on which patches lie, with whether it points out of the body.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    pub surface: Surface,
    pub same: bool,
    pub name: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub corners: Vec<Point>,
    pub cells: Vec<Cell>,
    pub sides: Vec<Side>,
    pub patches: Vec<Patch>,
    /// Name of each body.
    pub bodies: Vec<String>,
}

/// Groups that grow together.
pub struct Groups(Vec<usize>);

impl Groups {
    pub fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    pub fn of(&mut self, mut own: usize) -> usize {
        while self.0[own] != own {
            self.0[own] = self.0[self.0[own]];
            own = self.0[own];
        }
        own
    }

    pub fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.of(a), self.of(b));
        self.0[a.max(b)] = a.min(b);
    }
}

/// One pass of a patch along a cell.
struct Step {
    patch: usize,
    cell: usize,
    forward: bool,
    next: usize,
}

struct Weld<'a> {
    mesh: &'a Mesh,
    steps: Vec<Step>,
    /// The pass along the same cell in the other direction.
    twins: Vec<usize>,
    gone: Vec<bool>,
}

impl Mesh {
    /// Moves and turns everything. `turn` gives the new directions of the three axes.
    pub fn place(&mut self, turn: [Point; 3], at: Point) {
        let way = |own: Point| {
            let part = |axis: usize| {
                (0..3)
                    .map(|own_axis| own[own_axis] * turn[own_axis][axis])
                    .sum()
            };
            [part(0), part(1), part(2)]
        };
        let place = |own: Point| {
            let own: Point = way(own);
            [own[0] + at[0], own[1] + at[1], own[2] + at[2]]
        };
        let frame = |own: &mut Frame| {
            own.at = place(own.at);
            own.up = own.up.map(way);
            own.aside = own.aside.map(way);
        };
        for corner in &mut self.corners {
            *corner = place(*corner);
        }
        for cell in &mut self.cells {
            if let Some((own, _)) = &mut cell.circle {
                frame(own);
            }
        }
        for side in &mut self.sides {
            match &mut side.surface {
                Surface::Plane(own)
                | Surface::Cylinder { frame: own, .. }
                | Surface::Cone { frame: own, .. }
                | Surface::Sphere { frame: own, .. }
                | Surface::Torus { frame: own, .. } => frame(own),
                Surface::Turned { curve, at, axis } => {
                    *at = place(*at);
                    *axis = axis.map(way);
                    if let Curve::Circle { frame: own, .. } = curve {
                        frame(own);
                    }
                }
                Surface::Swept { .. } | Surface::Spline(_) => {}
            }
        }
    }

    /// Adds the bodies to a model and gives the volume of each.
    pub fn weld(&self, model: &mut Model) -> Result<Vec<f64>, String> {
        let weld = Weld::new(self)?;
        let base = model.corners.len();
        model.corners.extend(&self.corners);
        let surfaces = model.surfaces.len();
        model
            .surfaces
            .extend(self.sides.iter().map(|side| side.surface.clone()));
        let turns = weld.edges(model, base);
        let mut faces: BTreeMap<usize, Vec<Outline>> = BTreeMap::new();
        let mut groups = Groups::new(self.patches.len());
        let mut shells = Groups::new(self.patches.len());
        for (step, twin) in weld.twins.iter().enumerate() {
            let own = &weld.steps[step];
            shells.join(own.patch, weld.steps[*twin].patch);
            if weld.gone[own.cell] {
                groups.join(own.patch, weld.steps[*twin].patch);
            }
        }
        for patch in &self.patches {
            if patch.loops.is_empty() {
                return Err("a surface has no edge".to_owned());
            }
        }
        for (patch, path) in weld.outlines(&turns) {
            faces.entry(groups.of(patch)).or_default().push(Outline {
                outer: false,
                same: true,
                path: Path::Edges(path),
            });
        }
        let mut own_shells: BTreeMap<usize, (usize, f64, Vec<Face>)> = BTreeMap::new();
        for (group, mut outlines) in faces {
            mark_outer(model, &mut outlines);
            let patch = &self.patches[group];
            let side = &self.sides[patch.surface];
            let shell = own_shells.entry(shells.of(group)).or_default();
            shell.0 = patch.body;
            shell.2.push(Face {
                name: side.name.clone(),
                surface: surfaces + patch.surface,
                same: side.same,
                outlines,
            });
        }
        for (index, patch) in self.patches.iter().enumerate() {
            if let Some(shell) = own_shells.get_mut(&shells.of(index)) {
                shell.1 += patch.volume;
            }
        }
        let mut bodies: Vec<Vec<(f64, Vec<Face>)>> = vec![Vec::new(); self.bodies.len()];
        for (_, (body, volume, faces)) in own_shells {
            bodies[body].push((volume, faces));
        }
        let mut volumes = Vec::new();
        for (mut shells, name) in bodies.into_iter().zip(&self.bodies) {
            shells.sort_by(|a, b| b.0.total_cmp(&a.0));
            volumes.push(shells.iter().map(|shell| shell.0).sum());
            model.bodies.push(Body {
                name: name.clone(),
                shells: shells
                    .into_iter()
                    .map(|(_, faces)| Shell {
                        same: true,
                        closed: true,
                        faces,
                    })
                    .collect(),
                solid: true,
            });
        }
        Ok(volumes)
    }
}

/// The widest closed line of a face runs around its outside.
fn mark_outer(model: &Model, outlines: &mut [Outline]) {
    let wide = |outline: &Outline| {
        let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
        let Path::Edges(turns) = &outline.path else {
            return 0.0;
        };
        for (edge, _) in turns {
            for place in model.trace(&model.edges[*edge], 16) {
                for axis in 0..3 {
                    low[axis] = low[axis].min(place[axis]);
                    high[axis] = high[axis].max(place[axis]);
                }
            }
        }
        size(minus(high, low))
    };
    let outer =
        (0..outlines.len()).max_by(|a, b| wide(&outlines[*a]).total_cmp(&wide(&outlines[*b])));
    if let Some(outer) = outer {
        outlines[outer].outer = true;
        outlines.swap(0, outer);
    }
}

impl<'a> Weld<'a> {
    fn new(mesh: &'a Mesh) -> Result<Self, String> {
        let mut steps = Vec::new();
        let mut passes: Vec<Vec<usize>> = vec![Vec::new(); mesh.cells.len()];
        for (patch, own) in mesh.patches.iter().enumerate() {
            for path in &own.loops {
                let first = steps.len();
                for (index, (cell, forward)) in path.iter().enumerate() {
                    passes[*cell].push(steps.len());
                    steps.push(Step {
                        patch,
                        cell: *cell,
                        forward: *forward,
                        next: first + (index + 1) % path.len(),
                    });
                }
            }
        }
        let mut twins = vec![0; steps.len()];
        let mut gone = vec![false; mesh.cells.len()];
        for (cell, own) in passes.iter().enumerate() {
            match own.as_slice() {
                [] => {}
                [a, b] if steps[*a].forward != steps[*b].forward => {
                    (twins[*a], twins[*b]) = (*b, *a);
                    let side = |step: usize| mesh.patches[steps[step].patch].surface;
                    gone[cell] = !mesh.cells[cell].stays && side(*a) == side(*b);
                }
                _ => return Err("two parts of the body touch only along a line".to_owned()),
            }
        }
        let weld = Self {
            mesh,
            steps,
            twins,
            gone,
        };
        weld.one_fan()?;
        Ok(weld)
    }

    fn start(&self, step: usize) -> usize {
        let own = &self.steps[step];
        self.mesh.cells[own.cell].ends[usize::from(!own.forward)]
    }

    /// Makes sure that the patches around every corner hang together.
    fn one_fan(&self) -> Result<(), String> {
        let mut seen = vec![false; self.steps.len()];
        let mut corners = vec![false; self.mesh.corners.len()];
        for first in 0..self.steps.len() {
            if seen[first] {
                continue;
            }
            let corner = self.start(first);
            if std::mem::replace(&mut corners[corner], true) {
                return Err("two parts of the body touch only in a point".to_owned());
            }
            let mut step = first;
            while !seen[step] {
                seen[step] = true;
                step = self.steps[self.twins[step]].next;
            }
        }
        Ok(())
    }

    /// Joins cells that go straight on, and adds them to the model. Gives for each cell its edge
    /// and whether both run the same way.
    fn edges(&self, model: &mut Model, base: usize) -> Vec<(usize, bool)> {
        let cells = &self.mesh.cells;
        let used: Vec<bool> = {
            let mut used = vec![false; cells.len()];
            for step in &self.steps {
                used[step.cell] = !self.gone[step.cell];
            }
            used
        };
        let mut around: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
        for (cell, own) in cells.iter().enumerate().filter(|(cell, _)| used[*cell]) {
            for (end, corner) in own.ends.iter().enumerate() {
                around.entry(*corner).or_default().push((cell, end));
            }
        }
        let onward = |cell: usize, end: usize| {
            let own = around.get(&cells[cell].ends[end])?;
            let [a, b] = own.as_slice() else {
                return None;
            };
            let other = if *a == (cell, end) { *b } else { *a };
            let goes = cells[other.0].track == cells[cell].track
                && !cells[other.0].holds[other.1]
                && !cells[cell].holds[end];
            goes.then_some(other)
        };
        let mut turns = vec![(usize::MAX, true); cells.len()];
        for cell in (0..cells.len()).filter(|cell| used[*cell]) {
            if turns[cell].0 != usize::MAX {
                continue;
            }
            let (mut first, mut end) = (cell, 0);
            while let Some((other, other_end)) = onward(first, end) {
                (first, end) = (other, 1 - other_end);
                if first == cell {
                    break;
                }
            }
            let name = model.edges.len();
            let from = cells[first].ends[end];
            let (mut last, mut end) = (first, 1 - end);
            turns[last] = (name, end == 1);
            while let Some((other, other_end)) = onward(last, end) {
                if turns[other].0 != usize::MAX {
                    break;
                }
                (last, end) = (other, 1 - other_end);
                turns[last] = (name, end == 1);
            }
            let to = cells[last].ends[end];
            let (start, stop) = (self.mesh.corners[from], self.mesh.corners[to]);
            let curve = match cells[first].circle {
                Some((frame, radius)) => Curve::Circle { frame, radius },
                None => Curve::Line {
                    at: start,
                    way: unit(minus(stop, start)),
                    pace: 1.0,
                },
            };
            let same = cells[first].circle.is_none() || turns[first].1;
            model.edges.push(Edge {
                from: base + from,
                to: base + to,
                curve,
                same,
                flat: None,
            });
        }
        turns
    }

    /// The closed lines around the joined patches, each with one of its patches.
    fn outlines(&self, turns: &[(usize, bool)]) -> Vec<(usize, Vec<(usize, bool)>)> {
        let mut seen = vec![false; self.steps.len()];
        let mut outlines = Vec::new();
        for first in 0..self.steps.len() {
            if seen[first] || self.gone[self.steps[first].cell] {
                continue;
            }
            let mut path: Vec<(usize, bool)> = Vec::new();
            let mut step = first;
            while !seen[step] {
                seen[step] = true;
                let own = &self.steps[step];
                let (edge, along) = turns[own.cell];
                let turn = (edge, along == own.forward);
                if path.last() != Some(&turn) {
                    path.push(turn);
                }
                step = own.next;
                while self.gone[self.steps[step].cell] {
                    step = self.steps[self.twins[step]].next;
                }
            }
            if path.len() > 1 && path.first() == path.last() {
                path.pop();
            }
            outlines.push((self.steps[first].patch, path));
        }
        outlines
    }
}

impl Model {
    /// Numbers corners, edges and surfaces in the order in which a file names them, and drops
    /// those that nothing uses.
    pub fn tidy(&mut self) {
        let none = usize::MAX;
        let mut corners = (vec![none; self.corners.len()], Vec::new());
        let mut edges = (vec![none; self.edges.len()], Vec::new());
        let mut surfaces = (vec![none; self.surfaces.len()], Vec::new());
        let name = |own: &mut (Vec<usize>, Vec<usize>), index: usize| {
            if own.0[index] == none {
                own.0[index] = own.1.len();
                own.1.push(index);
            }
            own.0[index]
        };
        for shell in self.bodies.iter_mut().flat_map(|body| &mut body.shells) {
            for face in &mut shell.faces {
                for outline in &mut face.outlines {
                    match &mut outline.path {
                        Path::Corner(corner) => *corner = name(&mut corners, *corner),
                        Path::Edges(turns) => {
                            for (edge, _) in turns {
                                let own = &self.edges[*edge];
                                name(&mut corners, own.from);
                                name(&mut corners, own.to);
                                *edge = name(&mut edges, *edge);
                            }
                        }
                    }
                }
                face.surface = name(&mut surfaces, face.surface);
            }
        }
        let places = corners.1.iter().map(|corner| self.corners[*corner]);
        self.corners = places.collect();
        let own = edges.1.iter().map(|edge| {
            let edge = &self.edges[*edge];
            Edge {
                from: corners.0[edge.from],
                to: corners.0[edge.to],
                ..edge.clone()
            }
        });
        self.edges = own.collect();
        let own = surfaces.1.iter().map(|own| self.surfaces[*own].clone());
        self.surfaces = own.collect();
    }
}
