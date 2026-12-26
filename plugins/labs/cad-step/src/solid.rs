//! Bodies as their surfaces, edges and corners.

use std::f64::consts::TAU;

use crate::spline::{SplineCurve, SplineSurface};

pub type Point = [f64; 3];

pub fn plus(a: Point, b: Point, factor: f64) -> Point {
    [
        a[0] + b[0] * factor,
        a[1] + b[1] * factor,
        a[2] + b[2] * factor,
    ]
}

pub fn minus(a: Point, b: Point) -> Point {
    plus(a, b, -1.0)
}

pub fn dot(a: Point, b: Point) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn size(a: Point) -> f64 {
    dot(a, a).sqrt()
}

pub fn unit(a: Point) -> Point {
    let size = size(a);
    if size > 0.0 {
        a.map(|part| part / size)
    } else {
        a
    }
}

/// A place with directions, as the file gives them. A direction may be left out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub at: Point,
    pub up: Option<Point>,
    pub aside: Option<Point>,
}

impl Frame {
    pub fn new(at: Point, up: Point, aside: Point) -> Self {
        Self {
            at,
            up: Some(up),
            aside: Some(aside),
        }
    }

    /// The three directions, at right angles to each other.
    pub fn axes(&self) -> [Point; 3] {
        let up = unit(self.up.unwrap_or([0.0, 0.0, 1.0]));
        let flat = |own: Point| plus(own, up, -dot(own, up));
        let mut aside = flat(self.aside.unwrap_or([1.0, 0.0, 0.0]));
        if size(aside) < 1e-9 {
            aside = flat([1.0, 0.0, 0.0]);
        }
        if size(aside) < 1e-9 {
            aside = flat([0.0, 1.0, 0.0]);
        }
        let aside = unit(aside);
        [aside, cross(up, aside), up]
    }

    /// A place as seen from the frame.
    pub fn inside(&self, place: Point) -> Point {
        let own = minus(place, self.at);
        self.axes().map(|axis| dot(axis, own))
    }

    pub fn outside(&self, place: Point) -> Point {
        let axes = self.axes();
        let mut out = self.at;
        for (axis, part) in axes.into_iter().zip(place) {
            out = plus(out, axis, part);
        }
        out
    }
}

/// The endless curve on which an edge lies.
#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    Line { at: Point, way: Point, pace: f64 },
    Circle { frame: Frame, radius: f64 },
    Ellipse { frame: Frame, radii: [f64; 2] },
    Spline(SplineCurve),
}

/// The endless surface on which a face lies.
#[derive(Debug, Clone, PartialEq)]
pub enum Surface {
    Plane(Frame),
    Cylinder {
        frame: Frame,
        radius: f64,
    },
    /// `half` is the angle between axis and surface, in the angle unit of the file.
    Cone {
        frame: Frame,
        radius: f64,
        half: f64,
    },
    Sphere {
        frame: Frame,
        radius: f64,
    },
    Torus {
        frame: Frame,
        radii: [f64; 2],
    },
    /// A curve that moves along a direction.
    Swept {
        curve: Curve,
        way: Point,
        pace: f64,
    },
    /// A curve that turns around an axis.
    Turned {
        curve: Curve,
        at: Point,
        axis: Option<Point>,
    },
    Spline(SplineSurface),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub curve: Curve,
    /// Whether the edge runs the same way as its curve.
    pub same: bool,
    pub flat: Option<Flat>,
}

/// The same edge drawn on the surfaces beside it, in their own two directions. Every such curve
/// has 0 as its third number.
#[derive(Debug, Clone, PartialEq)]
pub struct Flat {
    /// The words of the file about the kind of curve and about which one counts.
    pub words: [String; 2],
    /// Surfaces of the model, each with the curve on it.
    pub curves: Vec<(usize, Curve)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Path {
    /// Edges one after the other, each with whether it is passed from its start to its end.
    Edges(Vec<(usize, bool)>),
    /// The face closes in one corner, as a whole sphere does.
    Corner(usize),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub outer: bool,
    pub same: bool,
    pub path: Path,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub name: String,
    /// Surface of the model.
    pub surface: usize,
    /// Whether the outside of the body lies on the side to which the surface points.
    pub same: bool,
    pub outlines: Vec<Outline>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shell {
    /// Whether the shell counts as written; the faces of a hollow are often turned over.
    pub same: bool,
    pub closed: bool,
    pub faces: Vec<Face>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub name: String,
    /// The outer shell first, then those around hollows. An open body is a set of shells.
    pub shells: Vec<Shell>,
    pub solid: bool,
}

/// Units of a file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Units {
    /// Millimetres in one unit of length.
    pub length: f64,
    /// Radians in one unit of angle.
    pub angle: f64,
    /// Distance under which two places count as one.
    pub near: f64,
}

impl Default for Units {
    fn default() -> Self {
        Self {
            length: 1.0,
            angle: 1.0,
            near: 1e-6,
        }
    }
}

/// One copy of a product inside another. The frame `inside` of the product comes to lie on the
/// frame `outside` of the other one.
#[derive(Debug, Clone, PartialEq)]
pub struct Use {
    pub name: String,
    pub product: usize,
    pub inside: Frame,
    pub outside: Frame,
}

/// A part or a group of parts, with its own bodies and with copies of other products.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Product {
    pub name: String,
    pub bodies: Vec<usize>,
    pub uses: Vec<Use>,
}

/// Everything that a file says about shape.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub name: String,
    pub units: Units,
    pub corners: Vec<Point>,
    pub surfaces: Vec<Surface>,
    pub edges: Vec<Edge>,
    pub bodies: Vec<Body>,
    /// How parts are put together. Empty when every body lies where it was drawn.
    pub products: Vec<Product>,
}

impl Curve {
    /// Place on the curve for a parameter; circles count in radians.
    pub fn at(&self, along: f64) -> Point {
        match self {
            Self::Line { at, way, pace } => plus(*at, unit(*way), pace * along),
            Self::Circle { frame, radius } => {
                frame.outside([radius * along.cos(), radius * along.sin(), 0.0])
            }
            Self::Ellipse { frame, radii } => {
                frame.outside([radii[0] * along.cos(), radii[1] * along.sin(), 0.0])
            }
            Self::Spline(spline) => spline.at(along),
        }
    }

    /// Distance of a place from the curve, close to 0 when it lies on it.
    pub fn away(&self, place: Point) -> f64 {
        match self {
            Self::Line { at, way, .. } => {
                let (way, own) = (unit(*way), minus(place, *at));
                size(plus(own, way, -dot(own, way)))
            }
            Self::Circle { frame, radius } => {
                let [x, y, z] = frame.inside(place);
                (x.hypot(y) - radius).hypot(z)
            }
            Self::Ellipse { .. } => size(minus(self.at(self.along(place)), place)),
            Self::Spline(spline) => size(minus(spline.at(spline.along(place)), place)),
        }
    }

    pub fn along(&self, place: Point) -> f64 {
        match self {
            Self::Line { at, way, pace } => dot(minus(place, *at), unit(*way)) / pace,
            Self::Circle { frame, .. } => {
                let [x, y, _] = frame.inside(place);
                y.atan2(x)
            }
            Self::Ellipse { frame, radii } => {
                let [x, y, _] = frame.inside(place);
                (y / radii[1]).atan2(x / radii[0])
            }
            Self::Spline(spline) => spline.along(place),
        }
    }
}

impl Surface {
    /// Distance of a place from the surface, for the surfaces where a formula gives it.
    pub fn away(&self, place: Point, angle: f64) -> Option<f64> {
        Some(match self {
            Self::Plane(frame) => frame.inside(place)[2].abs(),
            Self::Cylinder { frame, radius } => {
                let [x, y, _] = frame.inside(place);
                (x.hypot(y) - radius).abs()
            }
            Self::Cone {
                frame,
                radius,
                half,
            } => {
                let [x, y, z] = frame.inside(place);
                let (sin, cos) = (half * angle).sin_cos();
                let flat = x.hypot(y);
                let own = |flat: f64| ((flat - radius) * cos - z * sin).abs();
                own(flat).min(own(-flat))
            }
            Self::Sphere { frame, radius } => (size(minus(place, frame.at)) - radius).abs(),
            Self::Torus { frame, radii } => {
                let [x, y, z] = frame.inside(place);
                let flat = x.hypot(y);
                let own = |flat: f64| ((flat - radii[0]).hypot(z) - radii[1]).abs();
                own(flat).min(own(-flat))
            }
            _ => return None,
        })
    }
}

impl Model {
    /// Places along an edge, close enough together to draw it.
    pub fn trace(&self, edge: &Edge, steps: usize) -> Vec<Point> {
        let (from, to) = (self.corners[edge.from], self.corners[edge.to]);
        let (mut start, mut end) = (edge.curve.along(from), edge.curve.along(to));
        let closed = edge.from == edge.to;
        let period = match &edge.curve {
            Curve::Line { .. } => return vec![from, to],
            Curve::Circle { .. } | Curve::Ellipse { .. } => Some(TAU),
            Curve::Spline(spline) => {
                let (low, high) = spline.range();
                let whole = size(minus(spline.at(low), spline.at(high))) <= self.units.near * 10.0;
                (whole || closed).then_some(high - low)
            }
        };
        if let Some(period) = period {
            if edge.same && end <= start + 1e-9 {
                end += period;
            } else if !edge.same && start <= end + 1e-9 {
                start += period;
            }
        }
        let steps = match edge.curve {
            Curve::Spline(_) => steps,
            _ => ((end - start).abs() / TAU * steps as f64).ceil().max(2.0) as usize,
        };
        let mut places = vec![from];
        for step in 1..steps {
            let along = start + (end - start) * step as f64 / steps as f64;
            places.push(edge.curve.at(along));
        }
        places.push(to);
        places
    }

    pub fn faces_mut(&mut self) -> impl Iterator<Item = &mut Face> {
        let shells = self.bodies.iter_mut().flat_map(|body| &mut body.shells);
        shells.flat_map(|shell| &mut shell.faces)
    }

    pub fn faces(&self) -> impl Iterator<Item = &Face> {
        let shells = self.bodies.iter().flat_map(|body| &body.shells);
        shells.flat_map(|shell| &shell.faces)
    }
}
