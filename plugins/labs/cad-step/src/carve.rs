//! Steps that need a solid kernel: taking bodies away from each other and rounding edges.

use serde::{Deserialize, Serialize};

use crate::formula::Scalar;
use crate::solid::{dot, minus, plus, size, unit, Curve, Model, Path, Point};

/// Bodies after a step, with their volumes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Worked {
    pub model: Model,
    pub volumes: Vec<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edging {
    /// The edge becomes a part of a circle.
    #[default]
    Round,
    /// The edge is cut off, equally far on both sides.
    Bevel,
}

/// The kernel that works on whole bodies. Faces keep the names of the features they came from.
pub trait Kernel {
    /// Takes the bodies of `tool` away from those of `base`.
    fn carve(&self, base: &Model, tool: &Model) -> Result<Worked, String>;

    /// Rounds edges of `base`; the new faces get `name`.
    fn round(
        &self,
        base: &Model,
        edges: &[usize],
        radius: f64,
        kind: Edging,
        name: &str,
    ) -> Result<Worked, String>;
}

/// Stands in where no kernel is at hand.
pub struct NoKernel;

impl Kernel for NoKernel {
    fn carve(&self, _: &Model, _: &Model) -> Result<Worked, String> {
        Err("taking parts away from each other needs the solid kernel".to_owned())
    }

    fn round(&self, _: &Model, _: &[usize], _: f64, _: Edging, _: &str) -> Result<Worked, String> {
        Err("rounding edges needs the solid kernel".to_owned())
    }
}

/// Which edges a rounding takes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edges {
    #[default]
    All,
    /// Those around the highest place of the drawing.
    Top,
    Bottom,
    /// Straight ones that rise with the drawing.
    Upright,
    /// The edge next to each of these places.
    Near(Vec<[Scalar; 3]>),
    /// Edges between faces of these features. One name takes all edges of its faces.
    Of(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rounding {
    pub name: String,
    #[serde(default)]
    pub kind: Edging,
    pub radius: Scalar,
    #[serde(default)]
    pub edges: Edges,
    /// Left out for now.
    #[serde(default)]
    pub off: bool,
}

/// Distance of a place from a line of places.
fn beside(trace: &[Point], place: Point) -> f64 {
    let away = |pair: &[Point]| {
        let (way, own) = (minus(pair[1], pair[0]), minus(place, pair[0]));
        let along = (dot(own, way) / dot(way, way).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
        size(plus(own, way, -along))
    };
    trace.windows(2).map(away).fold(f64::INFINITY, f64::min)
}

impl Edges {
    /// Finds the edges in a model whose drawing rises along `up`.
    pub fn find(
        &self,
        model: &Model,
        up: Point,
        value: &dyn Fn(&Scalar) -> Result<f64, String>,
    ) -> Result<Vec<usize>, String> {
        let all = 0..model.edges.len();
        let trace = |edge: usize| model.trace(&model.edges[edge], 48);
        let flat = |sign: f64| {
            let heights: Vec<Vec<f64>> = all
                .clone()
                .map(|edge| trace(edge).iter().map(|own| dot(*own, up) * sign).collect())
                .collect();
            let most = heights
                .iter()
                .flatten()
                .fold(f64::NEG_INFINITY, |a, b| a.max(*b));
            let near = 1e-6 * most.abs().max(1.0);
            let level = |edge: &usize| heights[*edge].iter().all(|own| most - own < near);
            all.clone().filter(level).collect()
        };
        let found: Vec<usize> = match self {
            Self::All => all.collect(),
            Self::Top => flat(1.0),
            Self::Bottom => flat(-1.0),
            Self::Upright => all
                .filter(|edge| match &model.edges[*edge].curve {
                    Curve::Line { way, .. } => dot(unit(*way), up).abs() > 1.0 - 1e-9,
                    _ => false,
                })
                .collect(),
            Self::Near(places) => {
                let traces: Vec<Vec<Point>> = all.clone().map(trace).collect();
                let mut found = Vec::new();
                for place in places {
                    let mut at = [0.0; 3];
                    for (at, own) in at.iter_mut().zip(place) {
                        *at = value(own)?;
                    }
                    let away = |edge: &usize| beside(&traces[*edge], at);
                    found.extend(all.clone().min_by(|a, b| away(a).total_cmp(&away(b))));
                }
                found.sort_unstable();
                found.dedup();
                found
            }
            Self::Of(names) => Self::between(model, names)?,
        };
        if found.is_empty() {
            return Err("no edge of the part fits".to_owned());
        }
        Ok(found)
    }

    fn between(model: &Model, names: &[String]) -> Result<Vec<usize>, String> {
        let mut beside: Vec<Vec<&str>> = vec![Vec::new(); model.edges.len()];
        for face in model.faces() {
            for outline in &face.outlines {
                if let Path::Edges(turns) = &outline.path {
                    turns
                        .iter()
                        .for_each(|turn| beside[turn.0].push(&face.name));
                }
            }
        }
        for name in names {
            if !model.faces().any(|face| face.name == *name) {
                return Err(format!("no face of the part comes from “{name}”"));
            }
        }
        let fits = |edge: &usize| names.iter().all(|own| beside[*edge].contains(&&**own));
        Ok((0..model.edges.len())
            .filter(|edge| !names.is_empty() && fits(edge))
            .collect())
    }
}
