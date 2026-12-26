//! Builds a model from the records of a STEP file.

use std::collections::{BTreeMap, HashMap};

use crate::assembly;
use crate::part21::{File, Record, Value};
use crate::solid::{
    Body, Curve, Edge, Face, Flat, Frame, Model, Outline, Path, Point, Shell, Surface, Units,
};
use crate::spline::{SplineCurve, SplineSurface};

/// Edges and faces that a model may have together.
pub const MOST_PARTS: usize = 400_000;

/// Things in a file that say something other than shape. They are counted, not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Left {
    Colours,
    Placements,
    Measures,
    Meshes,
    Wires,
}

struct Import<'a> {
    file: &'a File<'a>,
    model: Model,
    corners: HashMap<u64, usize>,
    edges: HashMap<u64, usize>,
    surfaces: HashMap<u64, usize>,
    bodies: HashMap<u64, usize>,
    faces: usize,
    /// Whether curves on a surface are read, which have two directions.
    flat: bool,
}

pub(crate) type Read<T> = Result<T, String>;

fn at(values: &[Value], index: usize, id: u64) -> Read<&Value> {
    let value = values.get(index);
    value.ok_or_else(|| format!("record #{id} has too few values"))
}

fn wrong<T>(id: u64) -> impl FnOnce() -> Read<T> {
    move || Err(format!("record #{id} holds a value of the wrong kind"))
}

pub(crate) fn link(values: &[Value], index: usize, id: u64) -> Read<u64> {
    at(values, index, id)?.link().map_or_else(wrong(id), Ok)
}

fn number(values: &[Value], index: usize, id: u64) -> Read<f64> {
    at(values, index, id)?.number().map_or_else(wrong(id), Ok)
}

pub(crate) fn list(values: &[Value], index: usize, id: u64) -> Read<&[Value]> {
    at(values, index, id)?.list().map_or_else(wrong(id), Ok)
}

fn truth(values: &[Value], index: usize, id: u64) -> Read<bool> {
    at(values, index, id)?.truth().map_or_else(wrong(id), Ok)
}

fn word(values: &[Value], index: usize, id: u64) -> Read<String> {
    let name = at(values, index, id)?.name();
    name.map_or_else(wrong(id), |name| Ok(name.to_owned()))
}

fn numbers(values: &[Value], id: u64) -> Read<Vec<f64>> {
    let all: Option<Vec<f64>> = values.iter().map(Value::number).collect();
    all.map_or_else(wrong(id), Ok)
}

fn counts(values: &[Value], id: u64) -> Read<Vec<usize>> {
    Ok(numbers(values, id)?
        .into_iter()
        .map(|count| count as usize)
        .collect())
}

pub(crate) fn links(values: &[Value], id: u64) -> Read<Vec<u64>> {
    let all: Option<Vec<u64>> = values.iter().map(Value::link).collect();
    all.map_or_else(wrong(id), Ok)
}

pub(crate) fn title(values: &[Value]) -> String {
    let name = values.first().and_then(Value::text);
    name.unwrap_or_default().to_owned()
}

impl Import<'_> {
    fn record(&self, id: u64) -> Read<Record> {
        self.file.record(id)
    }

    fn point(&self, id: u64) -> Read<Point> {
        self.triple(id, "CARTESIAN_POINT")
    }

    fn triple(&self, id: u64, kind: &str) -> Read<Point> {
        let record = self.record(id)?;
        let values = record.values();
        if record.kind() != kind {
            return wrong(id)();
        }
        match numbers(list(values, 1, id)?, id)?.as_slice() {
            [x, y, z] if !self.flat => Ok([*x, *y, *z]),
            [x, y] if self.flat => Ok([*x, *y, 0.0]),
            _ => Err(format!("record #{id} has a wrong count of numbers")),
        }
    }

    fn way(&self, value: &Value) -> Read<Option<Point>> {
        value
            .link()
            .map(|id| self.triple(id, "DIRECTION"))
            .transpose()
    }

    fn frame(&self, id: u64) -> Read<Frame> {
        let record = self.record(id)?;
        let values = record.values();
        if self.flat && record.kind() == "AXIS2_PLACEMENT_2D" {
            return Ok(Frame {
                at: self.point(link(values, 1, id)?)?,
                up: None,
                aside: self.way(at(values, 2, id)?)?,
            });
        }
        if self.flat || record.kind() != "AXIS2_PLACEMENT_3D" {
            return wrong(id)();
        }
        Ok(Frame {
            at: self.point(link(values, 1, id)?)?,
            up: self.way(at(values, 2, id)?)?,
            aside: self.way(at(values, 3, id)?)?,
        })
    }

    fn vector(&self, id: u64) -> Read<(Point, f64)> {
        let record = self.record(id)?;
        let values = record.values();
        let way = self.triple(link(values, 1, id)?, "DIRECTION")?;
        Ok((way, number(values, 2, id)?))
    }

    fn poles(&self, values: &[Value], id: u64) -> Read<Vec<Point>> {
        let ids = links(values, id)?;
        ids.into_iter().map(|id| self.point(id)).collect()
    }

    fn curve(&self, id: u64, depth: usize) -> Read<Curve> {
        let record = self.record(id)?;
        let values = record.values();
        if depth > 4 {
            return Err(format!("curve #{id} refers to itself"));
        }
        match record.kind() {
            "LINE" => {
                let (way, pace) = self.vector(link(values, 2, id)?)?;
                let at = self.point(link(values, 1, id)?)?;
                Ok(Curve::Line { at, way, pace })
            }
            "CIRCLE" => Ok(Curve::Circle {
                frame: self.frame(link(values, 1, id)?)?,
                radius: number(values, 2, id)?,
            }),
            "ELLIPSE" => Ok(Curve::Ellipse {
                frame: self.frame(link(values, 1, id)?)?,
                radii: [number(values, 2, id)?, number(values, 3, id)?],
            }),
            "SURFACE_CURVE" | "SEAM_CURVE" | "INTERSECTION_CURVE" | "TRIMMED_CURVE" => {
                self.curve(link(values, 1, id)?, depth + 1)
            }
            "B_SPLINE_CURVE_WITH_KNOTS" => {
                self.spline_curve(&values[1..], &values[6.min(values.len())..], &[], id)
            }
            _ => {
                let base = record.part("B_SPLINE_CURVE");
                let knots = record.part("B_SPLINE_CURVE_WITH_KNOTS");
                let (Some(base), Some(knots)) = (base, knots) else {
                    return Err(unknown("curve", &record, id));
                };
                let weights = match record.part("RATIONAL_B_SPLINE_CURVE") {
                    Some(values) => numbers(list(values, 0, id)?, id)?,
                    None => Vec::new(),
                };
                self.spline_curve(base, knots, &weights, id)
            }
        }
    }

    fn spline_curve(
        &self,
        base: &[Value],
        knots: &[Value],
        weights: &[f64],
        id: u64,
    ) -> Read<Curve> {
        let spline = SplineCurve {
            degree: number(base, 0, id)? as usize,
            poles: self.poles(list(base, 1, id)?, id)?,
            words: [word(base, 2, id)?, word(base, 3, id)?, word(base, 4, id)?],
            counts: counts(list(knots, 0, id)?, id)?,
            knots: numbers(list(knots, 1, id)?, id)?,
            spacing: word(knots, 2, id)?,
            weights: weights.to_vec(),
        };
        if spline.sound() {
            Ok(Curve::Spline(spline))
        } else {
            Err(format!("the knots and poles of curve #{id} do not fit"))
        }
    }

    fn new_surface(&self, id: u64) -> Read<Surface> {
        let record = self.record(id)?;
        let values = record.values();
        let frame = || self.frame(link(values, 1, id)?);
        let size = |index: usize| number(values, index, id);
        Ok(match record.kind() {
            "PLANE" => Surface::Plane(frame()?),
            "CYLINDRICAL_SURFACE" => Surface::Cylinder {
                frame: frame()?,
                radius: size(2)?,
            },
            "CONICAL_SURFACE" => Surface::Cone {
                frame: frame()?,
                radius: size(2)?,
                half: size(3)?,
            },
            "SPHERICAL_SURFACE" => Surface::Sphere {
                frame: frame()?,
                radius: size(2)?,
            },
            "TOROIDAL_SURFACE" => Surface::Torus {
                frame: frame()?,
                radii: [size(2)?, size(3)?],
            },
            "SURFACE_OF_LINEAR_EXTRUSION" => {
                let (way, pace) = self.vector(link(values, 2, id)?)?;
                let curve = self.curve(link(values, 1, id)?, 0)?;
                Surface::Swept { curve, way, pace }
            }
            "SURFACE_OF_REVOLUTION" => {
                let axis = link(values, 2, id)?;
                let own = self.record(axis)?;
                Surface::Turned {
                    curve: self.curve(link(values, 1, id)?, 0)?,
                    at: self.point(link(own.values(), 1, axis)?)?,
                    axis: self.way(at(own.values(), 2, axis)?)?,
                }
            }
            "B_SPLINE_SURFACE_WITH_KNOTS" => {
                let knots = &values[8.min(values.len())..];
                self.spline_surface(&values[1..], knots, Vec::new(), id)?
            }
            _ => {
                let base = record.part("B_SPLINE_SURFACE");
                let knots = record.part("B_SPLINE_SURFACE_WITH_KNOTS");
                let (Some(base), Some(knots)) = (base, knots) else {
                    return Err(unknown("surface", &record, id));
                };
                let mut weights = Vec::new();
                if let Some(values) = record.part("RATIONAL_B_SPLINE_SURFACE") {
                    for row in list(values, 0, id)? {
                        weights.push(numbers(row.list().unwrap_or_default(), id)?);
                    }
                }
                self.spline_surface(base, knots, weights, id)?
            }
        })
    }

    fn spline_surface(
        &self,
        base: &[Value],
        knots: &[Value],
        weights: Vec<Vec<f64>>,
        id: u64,
    ) -> Read<Surface> {
        let rows = list(base, 2, id)?.iter();
        let poles: Read<Vec<_>> = rows
            .map(|row| self.poles(row.list().unwrap_or_default(), id))
            .collect();
        let spline = SplineSurface {
            degrees: [number(base, 0, id)? as usize, number(base, 1, id)? as usize],
            poles: poles?,
            words: [
                word(base, 3, id)?,
                word(base, 4, id)?,
                word(base, 5, id)?,
                word(base, 6, id)?,
            ],
            counts: [
                counts(list(knots, 0, id)?, id)?,
                counts(list(knots, 1, id)?, id)?,
            ],
            knots: [
                numbers(list(knots, 2, id)?, id)?,
                numbers(list(knots, 3, id)?, id)?,
            ],
            spacing: word(knots, 4, id)?,
            weights,
        };
        if spline.sound() {
            Ok(Surface::Spline(spline))
        } else {
            Err(format!("the knots and poles of surface #{id} do not fit"))
        }
    }

    fn corner(&mut self, id: u64) -> Read<usize> {
        if let Some(own) = self.corners.get(&id) {
            return Ok(*own);
        }
        let record = self.record(id)?;
        if record.kind() != "VERTEX_POINT" {
            return wrong(id)();
        }
        let place = self.point(link(record.values(), 1, id)?)?;
        self.model.corners.push(place);
        self.corners.insert(id, self.model.corners.len() - 1);
        Ok(self.model.corners.len() - 1)
    }

    /// An edge as a face passes it.
    fn turn(&mut self, id: u64) -> Read<(usize, bool)> {
        let record = self.record(id)?;
        if record.kind() != "ORIENTED_EDGE" {
            return wrong(id)();
        }
        let forward = truth(record.values(), 4, id)?;
        let id = link(record.values(), 3, id)?;
        if let Some(own) = self.edges.get(&id) {
            return Ok((*own, forward));
        }
        let record = self.record(id)?;
        let values = record.values();
        if record.kind() != "EDGE_CURVE" {
            return Err(unknown("edge", &record, id));
        }
        let edge = Edge {
            from: self.corner(link(values, 1, id)?)?,
            to: self.corner(link(values, 2, id)?)?,
            curve: self.curve(link(values, 3, id)?, 0)?,
            same: truth(values, 4, id)?,
            flat: self.flat(link(values, 3, id)?)?,
        };
        self.model.edges.push(edge);
        self.edges.insert(id, self.model.edges.len() - 1);
        if self.model.edges.len() + self.faces > MOST_PARTS {
            return Err(format!("the model has more than {MOST_PARTS} parts"));
        }
        Ok((self.model.edges.len() - 1, forward))
    }

    /// The copies of an edge on the surfaces beside it.
    fn flat(&mut self, id: u64) -> Read<Option<Flat>> {
        let record = self.record(id)?;
        let kind = record.kind();
        if !matches!(kind, "SURFACE_CURVE" | "SEAM_CURVE" | "INTERSECTION_CURVE") {
            return Ok(None);
        }
        let values = record.values();
        let mut curves = Vec::new();
        for id in links(list(values, 2, id)?, id)? {
            let record = self.record(id)?;
            if record.kind() != "PCURVE" {
                continue;
            }
            let surface = self.surface(link(record.values(), 1, id)?)?;
            let id = link(record.values(), 2, id)?;
            let record = self.record(id)?;
            let [curve] = links(list(record.values(), 1, id)?, id)?[..] else {
                return wrong(id)();
            };
            self.flat = true;
            let curve = self.curve(curve, 0);
            self.flat = false;
            curves.push((surface, curve?));
        }
        let words = [kind.to_owned(), word(values, 3, id)?];
        Ok((!curves.is_empty()).then_some(Flat { words, curves }))
    }

    fn surface(&mut self, id: u64) -> Read<usize> {
        if let Some(own) = self.surfaces.get(&id) {
            return Ok(*own);
        }
        let surface = self.new_surface(id)?;
        self.model.surfaces.push(surface);
        self.surfaces.insert(id, self.model.surfaces.len() - 1);
        Ok(self.model.surfaces.len() - 1)
    }

    fn outline(&mut self, id: u64) -> Read<Outline> {
        let bound = self.record(id)?;
        let own = link(bound.values(), 1, id)?;
        let record = self.record(own)?;
        let path = match record.kind() {
            "EDGE_LOOP" => {
                let mut turns = Vec::new();
                for edge in links(list(record.values(), 1, own)?, own)? {
                    turns.push(self.turn(edge)?);
                }
                Path::Edges(turns)
            }
            "VERTEX_LOOP" => Path::Corner(self.corner(link(record.values(), 1, own)?)?),
            _ => return Err(unknown("outline", &record, own)),
        };
        Ok(Outline {
            outer: bound.kind() == "FACE_OUTER_BOUND",
            same: truth(bound.values(), 2, id)?,
            path,
        })
    }

    fn face(&mut self, id: u64) -> Read<Face> {
        let record = self.record(id)?;
        let values = record.values();
        if !matches!(record.kind(), "ADVANCED_FACE" | "FACE_SURFACE") {
            return Err(unknown("face", &record, id));
        }
        self.faces += 1;
        let mut outlines = Vec::new();
        for bound in links(list(values, 1, id)?, id)? {
            outlines.push(self.outline(bound)?);
        }
        Ok(Face {
            name: title(values),
            surface: self.surface(link(values, 2, id)?)?,
            same: truth(values, 3, id)?,
            outlines,
        })
    }

    fn shell(&mut self, id: u64) -> Read<Shell> {
        let record = self.record(id)?;
        let mut own = (id, record, true);
        if own.1.kind().starts_with("ORIENTED_") {
            let inner = link(own.1.values(), 2, id)?;
            own = (inner, self.record(inner)?, truth(own.1.values(), 3, id)?);
        }
        let (id, record, same) = own;
        let closed = match record.kind() {
            "CLOSED_SHELL" => true,
            "OPEN_SHELL" => false,
            _ => return Err(unknown("shell", &record, id)),
        };
        let mut faces = Vec::new();
        for face in links(list(record.values(), 1, id)?, id)? {
            faces.push(self.face(face)?);
        }
        Ok(Shell {
            same,
            closed,
            faces,
        })
    }

    fn body(&mut self, id: u64) -> Read<()> {
        let record = self.record(id)?;
        let values = record.values();
        let mut shells = match record.kind() {
            "MANIFOLD_SOLID_BREP" => vec![link(values, 1, id)?],
            "SHELL_BASED_SURFACE_MODEL" => links(list(values, 1, id)?, id)?,
            _ => {
                let mut shells = links(list(values, 2, id)?, id)?;
                shells.insert(0, link(values, 1, id)?);
                shells
            }
        };
        let shells: Read<Vec<Shell>> = shells.drain(..).map(|id| self.shell(id)).collect();
        self.bodies.insert(id, self.model.bodies.len());
        self.model.bodies.push(Body {
            name: title(values),
            shells: shells?,
            solid: record.kind() != "SHELL_BASED_SURFACE_MODEL",
        });
        Ok(())
    }

    fn unit(&self, id: u64) -> Read<Option<(char, f64)>> {
        let record = self.record(id)?;
        let kind = if record.part("LENGTH_UNIT").is_some() {
            'l'
        } else if record.part("PLANE_ANGLE_UNIT").is_some() {
            'a'
        } else {
            return Ok(None);
        };
        if let Some(values) = record.part("SI_UNIT") {
            let factor = match values.first().and_then(Value::name) {
                None => 1.0,
                Some("KILO") => 1e3,
                Some("DECI") => 1e-1,
                Some("CENTI") => 1e-2,
                Some("MILLI") => 1e-3,
                Some("MICRO") => 1e-6,
                Some("NANO") => 1e-9,
                Some(other) => return Err(format!("the unit prefix {other} is not known")),
            };
            let factor = match (kind, values.first().and_then(Value::name)) {
                ('l', Some("MILLI")) => 1.0,
                ('l', _) => factor * 1e3,
                _ => factor,
            };
            return Ok(Some((kind, factor)));
        }
        let Some(values) = record.part("CONVERSION_BASED_UNIT") else {
            return Err(format!("unit #{id} is not known"));
        };
        let measure = self.record(link(values, 1, id)?)?;
        let part = measure.0.iter().find(|part| part.1.len() == 2);
        let Some((_, own)) = part else {
            return Err(format!("unit #{id} has no factor"));
        };
        let base = self.unit(link(own, 1, id)?)?.map_or(1.0, |unit| unit.1);
        Ok(Some((kind, number(own, 0, id)? * base)))
    }

    fn units(&mut self) -> Read<()> {
        let mut found: Option<Units> = None;
        let holds_shape = |record: &Record| {
            let size = record.part("GEOMETRIC_REPRESENTATION_CONTEXT");
            size.and_then(|values| values.first()?.number()) != Some(2.0)
        };
        for id in &self.file.order {
            if !self.file.kind(*id).is_empty() {
                continue;
            }
            let record = self.record(*id)?;
            let Some(values) = record.part("GLOBAL_UNIT_ASSIGNED_CONTEXT") else {
                continue;
            };
            if !holds_shape(&record) {
                continue;
            }
            let mut own = Units::default();
            for unit in links(list(values, 0, *id)?, *id)? {
                match self.unit(unit)? {
                    Some(('l', factor)) => own.length = factor,
                    Some((_, factor)) => own.angle = factor,
                    None => {}
                }
            }
            if let Some(values) = record.part("GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT") {
                for near in links(list(values, 0, *id)?, *id)? {
                    let near = self.record(near)?;
                    let own_near = near.values().first().and_then(Value::number);
                    own.near = own_near.filter(|near| *near > 0.0).unwrap_or(own.near);
                }
            }
            let same = |other: Units| other.length == own.length && other.angle == own.angle;
            if found.is_some_and(|other| !same(other)) {
                return Err("the parts of the file use different units".to_owned());
            }
            found = found.or(Some(own));
        }
        self.model.units = found.unwrap_or_default();
        Ok(())
    }
}

fn unknown(what: &str, record: &Record, id: u64) -> String {
    let kinds: Vec<&str> = record.0.iter().map(|part| part.0.as_str()).collect();
    format!(
        "{what} #{id} is a {}, which is not supported",
        kinds.join(" ")
    )
}

fn left(kind: &str) -> Option<Left> {
    Some(match kind {
        "STYLED_ITEM" | "OVER_RIDING_STYLED_ITEM" => Left::Colours,
        "NEXT_ASSEMBLY_USAGE_OCCURRENCE" | "MAPPED_ITEM" => Left::Placements,
        "GEOMETRIC_CURVE_SET" | "GEOMETRIC_SET" => Left::Wires,
        _ if kind.starts_with("TESSELLATED_") || kind.starts_with("TRIANGULATED_") => Left::Meshes,
        _ if kind.starts_with("DIMENSIONAL_") && kind != "DIMENSIONAL_EXPONENTS"
            || kind.ends_with("_TOLERANCE") =>
        {
            Left::Measures
        }
        _ => return None,
    })
}

/// The shapes of a file, and how many other things it holds that are not kept.
pub fn read(text: &[u8]) -> Result<(Model, BTreeMap<Left, usize>), String> {
    let file = File::open(text)?;
    let mut import = Import {
        file: &file,
        model: Model::default(),
        corners: HashMap::new(),
        edges: HashMap::new(),
        surfaces: HashMap::new(),
        bodies: HashMap::new(),
        faces: 0,
        flat: false,
    };
    import.units()?;
    let mut others = BTreeMap::new();
    for id in &file.order {
        let kind = file.kind(*id);
        match kind.as_str() {
            "MANIFOLD_SOLID_BREP" | "BREP_WITH_VOIDS" | "SHELL_BASED_SURFACE_MODEL" => {
                import.body(*id)?;
            }
            "FACETED_BREP" => {
                return Err(format!(
                    "body #{id} is a FACETED_BREP, which is not supported"
                ))
            }
            "PRODUCT" if import.model.name.is_empty() => {
                import.model.name = title(file.record(*id)?.values().get(1..).unwrap_or_default());
            }
            other => {
                if let Some(kind) = left(other) {
                    *others.entry(kind).or_insert(0) += 1;
                }
            }
        }
    }
    if import.model.bodies.is_empty() {
        return Err("the file holds no body made of surfaces".to_owned());
    }
    if others.contains_key(&Left::Placements) {
        let frame = |id| import.frame(id);
        let products = assembly::read(&file, &import.bodies, &frame).unwrap_or_default();
        let root = assembly::root(&products);
        import.model.products = products;
        if let Some(name) = root.filter(|_| import.model.copies().is_ok()) {
            import.model.name = name;
            others.remove(&Left::Placements);
        } else {
            import.model.products.clear();
        }
    }
    Ok((import.model, others))
}
