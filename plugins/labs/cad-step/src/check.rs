//! Whether the faces of a model really close bodies.

use serde::Serialize;

use crate::solid::{Body, Model, Path};

/// What is wrong with a model. All numbers are 0 for a sound one.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Checks {
    /// Edges of closed bodies that do not have a face on both sides.
    pub loose_edges: usize,
    /// Edges on which two faces disagree about where the outside is.
    pub turned_edges: usize,
    /// Outlines whose edges do not follow each other.
    pub open_outlines: usize,
    /// Corners that lie beside the curves or surfaces that meet there.
    pub corners_beside: usize,
    /// The largest such distance of the whole model, in its unit of length.
    pub farthest: f64,
}

impl Checks {
    pub fn sound(&self) -> bool {
        self.loose_edges + self.turned_edges + self.open_outlines + self.corners_beside == 0
    }
}

/// What one body consists of.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Parts {
    pub name: String,
    /// Whether the body is filled, and not only a skin.
    pub filled: bool,
    pub faces: usize,
    pub edges: usize,
    pub corners: usize,
    /// Closed rooms inside the body.
    pub hollows: usize,
    /// Holes that go through the body, when its faces close.
    pub through: Option<usize>,
}

struct Used {
    forward: Vec<u32>,
    back: Vec<u32>,
    corners: Vec<bool>,
}

fn parts(model: &Model, body: &Body, used: &mut Used, checks: &mut Checks) -> Parts {
    let (mut faces, mut edges, mut corners, mut inner) = (0, 0, 0, 0);
    let (mut own_edges, mut own_corners) = (Vec::new(), Vec::new());
    let mut meet = |corner: usize, used: &mut Used| {
        if !std::mem::replace(&mut used.corners[corner], true) {
            own_corners.push(corner);
        }
    };
    for face in body.shells.iter().flat_map(|shell| &shell.faces) {
        faces += 1;
        inner += face.outlines.len().max(1) - 1;
        for outline in &face.outlines {
            let path = match &outline.path {
                Path::Corner(corner) => {
                    meet(*corner, used);
                    continue;
                }
                Path::Edges(path) => path,
            };
            let ends = |(edge, forward): (usize, bool)| {
                let edge = &model.edges[edge];
                if forward {
                    (edge.from, edge.to)
                } else {
                    (edge.to, edge.from)
                }
            };
            let next = path.iter().cycle().skip(1);
            let follows = path.iter().zip(next).all(|(a, b)| ends(*a).1 == ends(*b).0);
            checks.open_outlines += usize::from(!follows || path.is_empty());
            for step in path {
                let (edge, forward) = *step;
                if used.forward[edge] + used.back[edge] == 0 {
                    own_edges.push(edge);
                    meet(model.edges[edge].from, used);
                    meet(model.edges[edge].to, used);
                }
                if forward == outline.same {
                    used.forward[edge] += 1;
                } else {
                    used.back[edge] += 1;
                }
            }
        }
    }
    let mut closed = body.shells.iter().all(|shell| shell.closed) || body.solid;
    for edge in &own_edges {
        let (forward, back) = (used.forward[*edge], used.back[*edge]);
        if closed && forward + back != 2 {
            checks.loose_edges += 1;
        } else if forward > 1 || back > 1 {
            checks.turned_edges += 1;
        }
        used.forward[*edge] = 0;
        used.back[*edge] = 0;
    }
    closed &= checks.loose_edges == 0;
    for corner in &own_corners {
        used.corners[*corner] = false;
    }
    edges += own_edges.len();
    corners += own_corners.len();
    let whole = 2 * body.shells.len() + edges + inner;
    let through = (whole >= corners + faces && (whole - corners - faces).is_multiple_of(2))
        .then(|| (whole - corners - faces) / 2);
    Parts {
        name: body.name.clone(),
        filled: body.solid,
        faces,
        edges,
        corners,
        hollows: if body.solid { body.shells.len() - 1 } else { 0 },
        through: through.filter(|_| closed),
    }
}

/// Goes through every body, edge and corner.
pub fn check(model: &Model) -> (Checks, Vec<Parts>) {
    let mut checks = Checks::default();
    let mut used = Used {
        forward: vec![0; model.edges.len()],
        back: vec![0; model.edges.len()],
        corners: vec![false; model.corners.len()],
    };
    let bodies = model.bodies.iter();
    let bodies = bodies
        .map(|body| parts(model, body, &mut used, &mut checks))
        .collect();
    let mut beside = vec![false; model.corners.len()];
    let near = model.units.near.max(1e-7) * 1.01;
    let mut meets = |corner: usize, away: f64| {
        checks.farthest = checks.farthest.max(away);
        beside[corner] |= away > near;
    };
    for edge in &model.edges {
        for corner in [edge.from, edge.to] {
            meets(corner, edge.curve.away(model.corners[corner]));
        }
    }
    for face in model.faces() {
        let surface = &model.surfaces[face.surface];
        for outline in &face.outlines {
            let mut reach = |corner: usize| {
                if let Some(away) = surface.away(model.corners[corner], model.units.angle) {
                    meets(corner, away);
                }
            };
            match &outline.path {
                Path::Corner(corner) => reach(*corner),
                Path::Edges(path) => {
                    for (edge, _) in path {
                        reach(model.edges[*edge].from);
                        reach(model.edges[*edge].to);
                    }
                }
            }
        }
    }
    checks.corners_beside = beside.iter().filter(|own| **own).count();
    (checks, bodies)
}
