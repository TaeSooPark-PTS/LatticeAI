//! Designs: named sizes and features, from which the bodies are built anew after every change.

use serde::{Deserialize, Serialize};

use crate::formula::{Parameter, Scalar, Sizes};
use crate::plane::{distance, Curve, Place, MOST_CURVES, NEAR};
use crate::solid::{Model, Units};
use crate::stacked::Region;
use crate::{stacked, turned};

const MOST_COPIES: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Mm,
    Cm,
    M,
    Inch,
}

impl Unit {
    pub fn millimetres(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Cm => 10.0,
            Self::M => 1e3,
            Self::Inch => 25.4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub name: String,
    #[serde(default)]
    pub unit: Unit,
    #[serde(default)]
    pub parameters: Vec<Parameter>,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Outlines rise straight up between two heights.
    #[default]
    Stacked,
    /// Outlines turn around an axis.
    Turned,
}

/// Where the drawing of a part lies.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Facing {
    #[default]
    Up,
    Front,
    Right,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub at: [Scalar; 3],
    #[serde(default)]
    pub facing: Facing,
    pub features: Vec<Feature>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Work {
    #[default]
    Add,
    Cut,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    pub name: String,
    #[serde(default)]
    pub work: Work,
    pub shape: Shape,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Scalar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Scalar>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeat: Vec<Repeat>,
    /// Left out for now.
    #[serde(default)]
    pub off: bool,
}

type Pair = [Scalar; 2];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Shape {
    /// `at` is the lower left corner.
    Rectangle {
        at: Pair,
        size: Pair,
        #[serde(default)]
        round: Scalar,
    },
    Circle {
        at: Pair,
        radius: Scalar,
    },
    /// All sides are equally long. The radius reaches the corners.
    Polygon {
        at: Pair,
        radius: Scalar,
        sides: usize,
        #[serde(default)]
        angle: Scalar,
    },
    Slot {
        from: Pair,
        to: Pair,
        radius: Scalar,
    },
    /// Any outline of lines and arcs. It closes by itself.
    Path {
        start: Pair,
        steps: Vec<Step>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Step {
    /// `round` rounds the corner at the end, between two lines.
    Line {
        to: Pair,
        #[serde(default)]
        round: Scalar,
    },
    Arc {
        to: Pair,
        through: Pair,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Repeat {
    Row {
        count: Scalar,
        step: Pair,
    },
    /// `angle` is the whole angle in degrees over which the copies spread.
    Ring {
        count: Scalar,
        around: Pair,
        #[serde(default = "full")]
        angle: Scalar,
    },
}

fn full() -> Scalar {
    Scalar::Number(360.0)
}

/// What came out of a design.
#[derive(Debug, Clone, PartialEq)]
pub struct Built {
    pub model: Model,
    /// For each part the volume of each of its bodies.
    pub volumes: Vec<Vec<f64>>,
    /// Part and feature that change nothing.
    pub idle: Vec<(String, String)>,
}

struct Maker<'a> {
    sizes: Sizes<'a>,
}

/// The circle through three places, and whether they go against the clock.
fn through(a: Place, b: Place, c: Place) -> Result<(Place, bool), String> {
    let (p, q) = ([b[0] - a[0], b[1] - a[1]], [c[0] - a[0], c[1] - a[1]]);
    let bend = 2.0 * (p[0] * q[1] - p[1] * q[0]);
    let (one, two) = (p[0] * p[0] + p[1] * p[1], q[0] * q[0] + q[1] * q[1]);
    if bend.abs() < 1e-9 * one.max(two) {
        return Err("the three places of an arc lie on a line".to_owned());
    }
    let x = (q[1] * one - p[1] * two) / bend;
    let y = (p[0] * two - q[0] * one) / bend;
    Ok(([a[0] + x, a[1] + y], bend > 0.0))
}

/// Rounds the corner between two lines.
fn round(from: Place, corner: Place, to: Place, radius: f64) -> Result<(Place, Curve), String> {
    let way = |to: Place| {
        let length = distance(corner, to);
        [(to[0] - corner[0]) / length, (to[1] - corner[1]) / length]
    };
    let (a, b) = (way(from), way(to));
    let bend = a[0] * b[1] - a[1] * b[0];
    let half = bend.abs().atan2(a[0] * b[0] + a[1] * b[1]) / 2.0;
    let reach = radius / half.tan();
    let short = distance(from, corner).min(distance(corner, to));
    if bend.abs() < 1e-9 || reach > short + NEAR {
        return Err("a corner has no room for its rounding".to_owned());
    }
    let along = |way: Place| [corner[0] + way[0] * reach, corner[1] + way[1] * reach];
    let (start, end) = (along(a), along(b));
    let side = if bend > 0.0 { 1.0 } else { -1.0 };
    let center = [
        start[0] - a[1] * side * radius,
        start[1] + a[0] * side * radius,
    ];
    let left = bend < 0.0;
    let arc = Curve::Arc {
        from: start,
        to: end,
        center,
        left,
    };
    Ok((start, arc))
}

/// Lines through corners, each with the radius of its rounding.
fn outline(corners: &[(Place, f64)]) -> Result<Vec<Curve>, String> {
    let count = corners.len();
    let mut arcs = Vec::with_capacity(count);
    for (index, (corner, radius)) in corners.iter().enumerate() {
        let before = corners[(index + count - 1) % count].0;
        let after = corners[(index + 1) % count].0;
        arcs.push(if *radius > 0.0 {
            Some(round(before, *corner, after, *radius)?)
        } else {
            None
        });
    }
    let mut curves = Vec::new();
    for index in 0..count {
        let next = (index + 1) % count;
        let from = arcs[index].map_or(corners[index].0, |arc| arc.1.ends().1);
        let to = arcs[next].map_or(corners[next].0, |arc| arc.0);
        let own = [to[0] - from[0], to[1] - from[1]];
        let (a, b) = (corners[index].0, corners[next].0);
        if own[0] * (b[0] - a[0]) + own[1] * (b[1] - a[1]) < -NEAR {
            return Err("two roundings overlap".to_owned());
        }
        if distance(from, to) > 2.0 * NEAR {
            curves.push(Curve::Line { from, to });
        }
        curves.extend(arcs[next].map(|arc| arc.1));
    }
    Ok(curves)
}

fn circle(center: Place, radius: f64) -> Vec<Curve> {
    let [x, y] = center;
    let (right, left) = ([x + radius, y], [x - radius, y]);
    let arc = |from: Place, to: Place| Curve::Arc {
        from,
        to,
        center,
        left: true,
    };
    vec![arc(right, left), arc(left, right)]
}

impl Maker<'_> {
    fn pair(&self, pair: &Pair) -> Result<Place, String> {
        Ok([self.sizes.value(&pair[0])?, self.sizes.value(&pair[1])?])
    }

    fn positive(&self, scalar: &Scalar, what: &str) -> Result<f64, String> {
        let value = self.sizes.value(scalar)?;
        if value > 2.0 * NEAR {
            Ok(value)
        } else {
            Err(format!("the {what} must be above 0"))
        }
    }

    fn not_negative(&self, scalar: &Scalar) -> Result<f64, String> {
        let value = self.sizes.value(scalar)?;
        if value >= 0.0 {
            Ok(value)
        } else {
            Err("a rounding must not be below 0".to_owned())
        }
    }

    fn shape(&self, shape: &Shape) -> Result<Vec<Curve>, String> {
        match shape {
            Shape::Rectangle { at, size, round } => {
                let [x, y] = self.pair(at)?;
                let wide = self.positive(&size[0], "width")?;
                let high = self.positive(&size[1], "height")?;
                let round = self.not_negative(round)?;
                let corners = [[x, y], [x + wide, y], [x + wide, y + high], [x, y + high]];
                outline(&corners.map(|corner| (corner, round)))
            }
            Shape::Circle { at, radius } => {
                Ok(circle(self.pair(at)?, self.positive(radius, "radius")?))
            }
            Shape::Polygon {
                at,
                radius,
                sides,
                angle,
            } => {
                let center = self.pair(at)?;
                let radius = self.positive(radius, "radius")?;
                let angle = self.sizes.value(angle)?;
                if !(3..=360).contains(sides) {
                    return Err("a polygon has 3 to 360 sides".to_owned());
                }
                let corner = |index: usize| {
                    let place = [center[0] + radius, center[1]];
                    let own = angle + 360.0 * index as f64 / *sides as f64;
                    (rotated(place, center, own), 0.0)
                };
                outline(&(0..*sides).map(corner).collect::<Vec<_>>())
            }
            Shape::Slot { from, to, radius } => {
                let (from, to) = (self.pair(from)?, self.pair(to)?);
                let radius = self.positive(radius, "radius")?;
                let length = distance(from, to);
                if length <= 2.0 * NEAR {
                    return Err("a slot must have a length".to_owned());
                }
                let side = [
                    (to[1] - from[1]) / length * radius,
                    (from[0] - to[0]) / length * radius,
                ];
                let beside = |place: Place, sign: f64| {
                    [place[0] + side[0] * sign, place[1] + side[1] * sign]
                };
                let line = |from: Place, to: Place| Curve::Line { from, to };
                let arc = |center: Place, sign: f64| Curve::Arc {
                    from: beside(center, sign),
                    to: beside(center, -sign),
                    center,
                    left: true,
                };
                Ok(vec![
                    line(beside(from, 1.0), beside(to, 1.0)),
                    arc(to, 1.0),
                    line(beside(to, -1.0), beside(from, -1.0)),
                    arc(from, -1.0),
                ])
            }
            Shape::Path { start, steps } => self.path(self.pair(start)?, steps),
        }
    }

    fn path(&self, start: Place, steps: &[Step]) -> Result<Vec<Curve>, String> {
        let mut curves: Vec<Curve> = Vec::new();
        let mut rounds = Vec::new();
        let mut at = start;
        for step in steps {
            let (curve, round) = match step {
                Step::Line { to, round } => {
                    let to = self.pair(to)?;
                    (Curve::Line { from: at, to }, self.not_negative(round)?)
                }
                Step::Arc { to, through: over } => {
                    let to = self.pair(to)?;
                    let (center, left) = through(at, self.pair(over)?, to)?;
                    let arc = Curve::Arc {
                        from: at,
                        to,
                        center,
                        left,
                    };
                    (arc, 0.0)
                }
            };
            at = curve.ends().1;
            if distance(curve.ends().0, at) <= 2.0 * NEAR {
                return Err("a step of the outline has no length".to_owned());
            }
            curves.push(curve);
            rounds.push(round);
        }
        if distance(at, start) > 2.0 * NEAR {
            curves.push(Curve::Line {
                from: at,
                to: start,
            });
            rounds.push(0.0);
        }
        let mut out = Vec::new();
        let count = curves.len();
        let mut begin = start;
        for index in 0..count {
            let next = (index + 1) % count;
            let mut curve = curves[index];
            let corner = curve.ends().1;
            let mut arc = None;
            if rounds[index] > 0.0 {
                let (Curve::Line { from, .. }, Curve::Line { to, .. }) = (curve, curves[next])
                else {
                    return Err("only a corner between two lines can be rounded".to_owned());
                };
                let (stop, own) = round(from, corner, to, rounds[index])?;
                curve = Curve::Line { from, to: stop };
                arc = Some(own);
            }
            if let Curve::Line { to, .. } = curve {
                curve = Curve::Line { from: begin, to };
            }
            if curve.length() > 2.0 * NEAR {
                out.push(curve);
            }
            begin = arc.map_or(corner, |arc| arc.ends().1);
            out.extend(arc);
        }
        if let (Some(Curve::Line { from, .. }), true) = (out.first_mut(), rounds[count - 1] > 0.0) {
            *from = begin;
        }
        Ok(out)
    }

    fn copies(&self, outline: Vec<Curve>, repeat: &[Repeat]) -> Result<Vec<Vec<Curve>>, String> {
        let mut all = vec![outline];
        for own in repeat {
            let (Repeat::Row { count, .. } | Repeat::Ring { count, .. }) = own;
            let count = self.sizes.value(count)?.round();
            if !(1.0..=MOST_COPIES as f64).contains(&count) {
                return Err(format!("a feature repeats 1 to {MOST_COPIES} times"));
            }
            let count = count as usize;
            let curves: usize = all.iter().map(Vec::len).sum();
            if curves * count > MOST_CURVES {
                return Err(format!("a drawing may have at most {MOST_CURVES} lines"));
            }
            let mut next = Vec::with_capacity(all.len() * count);
            for index in 0..count {
                let place: Box<dyn Fn(Place) -> Place> = match own {
                    Repeat::Row { step, .. } => {
                        let step = self.pair(step)?;
                        let index = index as f64;
                        Box::new(move |own| [own[0] + step[0] * index, own[1] + step[1] * index])
                    }
                    Repeat::Ring { around, angle, .. } => {
                        let around = self.pair(around)?;
                        let angle = self.sizes.value(angle)?;
                        let gaps = if (angle.abs() - 360.0).abs() < 1e-9 {
                            count
                        } else {
                            (count - 1).max(1)
                        };
                        let angle = angle * index as f64 / gaps as f64;
                        Box::new(move |own| rotated(own, around, angle))
                    }
                };
                for outline in &all {
                    next.push(outline.iter().map(|curve| moved(curve, &place)).collect());
                }
            }
            all = next;
        }
        Ok(all)
    }

    fn regions(&self, part: &Part, index: usize) -> Result<Vec<Region>, String> {
        let feature = &part.features[index];
        let turned = part.kind == Kind::Turned;
        let range = match (&feature.from, &feature.to) {
            (None, None) if turned => (0.0, 1.0),
            (Some(from), Some(to)) if !turned => (self.sizes.value(from)?, self.sizes.value(to)?),
            _ if turned => return Err("a turned part has no heights from and to".to_owned()),
            _ => return Err("the heights from and to are missing".to_owned()),
        };
        if range.1 - range.0 <= 2.0 * NEAR {
            return Err("the height “to” must lie above “from”".to_owned());
        }
        let rings = |own: &Repeat| matches!(own, Repeat::Ring { .. });
        if turned && feature.repeat.iter().any(rings) {
            return Err("a turned part repeats only in rows".to_owned());
        }
        let copies = self.copies(self.shape(&feature.shape)?, &feature.repeat)?;
        let region = |outline: Vec<Curve>| Region {
            feature: index,
            outline,
            from: range.0,
            to: range.1,
            add: feature.work == Work::Add,
        };
        Ok(copies.into_iter().map(region).collect())
    }
}

/// Turns a place by an angle in degrees. Right angles stay exact.
fn rotated(place: Place, around: Place, angle: f64) -> Place {
    let (sin, cos) = match angle.rem_euclid(360.0) {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        angle => angle.to_radians().sin_cos(),
    };
    let own = [place[0] - around[0], place[1] - around[1]];
    [
        around[0] + own[0] * cos - own[1] * sin,
        around[1] + own[0] * sin + own[1] * cos,
    ]
}

fn moved(curve: &Curve, place: &dyn Fn(Place) -> Place) -> Curve {
    match *curve {
        Curve::Line { from, to } => Curve::Line {
            from: place(from),
            to: place(to),
        },
        Curve::Arc {
            from,
            to,
            center,
            left,
        } => Curve::Arc {
            from: place(from),
            to: place(to),
            center: place(center),
            left,
        },
    }
}

impl Design {
    pub fn build(&self) -> Result<Built, String> {
        let maker = Maker {
            sizes: Sizes::new(&self.parameters)?,
        };
        let mut built = Built {
            model: Model {
                name: self.name.clone(),
                units: Units {
                    length: self.unit.millimetres(),
                    ..Units::default()
                },
                ..Model::default()
            },
            volumes: Vec::new(),
            idle: Vec::new(),
        };
        for part in &self.parts {
            let inside = |error: String| format!("{}: {error}", part.name);
            let mut regions = Vec::new();
            for (index, feature) in part.features.iter().enumerate() {
                if !feature.off {
                    let own = maker.regions(part, index);
                    regions
                        .extend(own.map_err(|error| inside(format!("{}: {error}", feature.name)))?);
                }
            }
            let names: Vec<String> = part.features.iter().map(|own| own.name.clone()).collect();
            let (mut mesh, useful) = match part.kind {
                Kind::Stacked => stacked::build(&regions, &names),
                Kind::Turned => turned::build(&regions, &names),
            }
            .map_err(inside)?;
            if mesh.patches.is_empty() {
                return Err(inside("nothing is left of the part".to_owned()));
            }
            mesh.bodies.fill(part.name.clone());
            let mut at = [0.0; 3];
            for (at, own) in at.iter_mut().zip(&part.at) {
                *at = maker.sizes.value(own).map_err(inside)?;
            }
            let turn = match part.facing {
                Facing::Up => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                Facing::Front => [[1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]],
                Facing::Right => [[0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
            };
            mesh.place(turn, at);
            built
                .volumes
                .push(mesh.weld(&mut built.model).map_err(inside)?);
            for (feature, useful) in part.features.iter().zip(useful) {
                if !useful && !feature.off {
                    built.idle.push((part.name.clone(), feature.name.clone()));
                }
            }
        }
        built.model.tidy();
        Ok(built)
    }
}
