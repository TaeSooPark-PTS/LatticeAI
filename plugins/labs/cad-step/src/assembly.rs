//! Parts that are put together: where each copy lies, and how a file says so.

use std::collections::{HashMap, HashSet};

use crate::import::{link, links, list, title, Read};
use crate::part21::{File, Record, Value};
use crate::solid::{dot, plus, Frame, Model, Point, Product, Use};

/// Copies that one model may show.
pub const MOST_COPIES: usize = 20_000;
const DEEPEST: usize = 64;

/// A turn followed by a move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// Where the three axes point afterwards.
    pub axes: [Point; 3],
    pub at: Point,
}

impl Motion {
    pub const NONE: Self = Self {
        axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        at: [0.0; 3],
    };

    fn of(own: &Use) -> Self {
        let (from, to) = (own.inside.axes(), own.outside.axes());
        let turned = |axis: usize| {
            let part = |index: usize| from[index][axis];
            let flat = plus(to[0].map(|own| own * part(0)), to[1], part(1));
            plus(flat, to[2], part(2))
        };
        let axes = [turned(0), turned(1), turned(2)];
        let turn = Self { axes, at: [0.0; 3] };
        let at = plus(own.outside.at, turn.place(own.inside.at), -1.0);
        Self { axes, at }
    }

    pub fn place(&self, own: Point) -> Point {
        let mut out = self.at;
        for (axis, part) in self.axes.iter().zip(own) {
            out = plus(out, *axis, part);
        }
        out
    }

    fn after(&self, first: &Self) -> Self {
        let turn = Self {
            at: [0.0; 3],
            ..*self
        };
        Self {
            axes: first.axes.map(|axis| turn.place(axis)),
            at: self.place(first.at),
        }
    }
}

/// Bodies of the model that are shown together, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct Copy {
    pub name: String,
    pub bodies: Vec<usize>,
    pub motion: Motion,
}

impl Model {
    /// Every place at which bodies appear.
    pub fn copies(&self) -> Result<Vec<Copy>, String> {
        if self.products.is_empty() {
            return Ok(vec![Copy {
                name: self.name.clone(),
                bodies: (0..self.bodies.len()).collect(),
                motion: Motion::NONE,
            }]);
        }
        let mut used = vec![false; self.products.len()];
        for own in self.products.iter().flat_map(|product| &product.uses) {
            used[own.product] = true;
        }
        let mut copies = Vec::new();
        let mut open: Vec<(usize, String, Motion, usize)> = (0..used.len())
            .rev()
            .filter(|index| !used[*index])
            .map(|index| (index, self.products[index].name.clone(), Motion::NONE, 0))
            .collect();
        if open.is_empty() {
            return Err("a group of parts holds itself".to_owned());
        }
        while let Some((index, name, motion, depth)) = open.pop() {
            if depth > DEEPEST {
                return Err("a group of parts holds itself, or groups lie too deep".to_owned());
            }
            if copies.len() + open.len() > MOST_COPIES {
                return Err(format!("a model may show at most {MOST_COPIES} parts"));
            }
            let product = &self.products[index];
            for own in product.uses.iter().rev() {
                let name = Some(&own.name).filter(|name| !name.is_empty());
                let name = name.unwrap_or(&self.products[own.product].name).clone();
                open.push((own.product, name, motion.after(&Motion::of(own)), depth + 1));
            }
            if !product.bodies.is_empty() {
                copies.push(Copy {
                    name,
                    bodies: product.bodies.clone(),
                    motion,
                });
            }
        }
        Ok(copies)
    }

    /// Adds the bodies of another model, which keep their places.
    pub fn absorb(&mut self, other: Self) {
        let corners = self.corners.len();
        let (edges, surfaces) = (self.edges.len(), self.surfaces.len());
        self.corners.extend(other.corners);
        self.surfaces.extend(other.surfaces);
        self.edges.extend(other.edges.into_iter().map(|mut edge| {
            edge.from += corners;
            edge.to += corners;
            for (surface, _) in edge.flat.iter_mut().flat_map(|flat| &mut flat.curves) {
                *surface += surfaces;
            }
            edge
        }));
        self.bodies.extend(other.bodies.into_iter().map(|mut body| {
            for face in body.shells.iter_mut().flat_map(|shell| &mut shell.faces) {
                face.surface += surfaces;
                for outline in &mut face.outlines {
                    match &mut outline.path {
                        crate::solid::Path::Corner(corner) => *corner += corners,
                        crate::solid::Path::Edges(turns) => {
                            turns.iter_mut().for_each(|turn| turn.0 += edges);
                        }
                    }
                }
            }
            body
        }));
    }

    /// The edges around each body.
    pub fn edges_of(&self, bodies: &[usize]) -> Vec<usize> {
        let mut edges: Vec<usize> = bodies
            .iter()
            .flat_map(|body| &self.bodies[*body].shells)
            .flat_map(|shell| &shell.faces)
            .flat_map(|face| &face.outlines)
            .filter_map(|outline| match &outline.path {
                crate::solid::Path::Edges(turns) => Some(turns.iter().map(|turn| turn.0)),
                crate::solid::Path::Corner(_) => None,
            })
            .flatten()
            .collect();
        edges.sort_unstable();
        edges.dedup();
        edges
    }
}

/// The frame of a part that is turned around the three axes, in degrees, and then moved.
pub fn frame(turn: Point, at: Point) -> Frame {
    let mut axes = Motion::NONE.axes;
    for (axis, angle) in turn.into_iter().enumerate() {
        let (sin, cos) = match angle.rem_euclid(360.0) {
            0.0 => (0.0, 1.0),
            90.0 => (1.0, 0.0),
            180.0 => (0.0, -1.0),
            270.0 => (-1.0, 0.0),
            angle => angle.to_radians().sin_cos(),
        };
        let (one, two) = ((axis + 1) % 3, (axis + 2) % 3);
        for own in &mut axes {
            let (a, b) = (own[one], own[two]);
            own[one] = a * cos - b * sin;
            own[two] = a * sin + b * cos;
        }
    }
    Frame::new(at, axes[2], axes[0])
}

/// Whether two frames mean the same place.
pub fn same(a: &Frame, b: &Frame) -> bool {
    let near = |a: Point, b: Point| {
        let gap = plus(a, b, -1.0);
        dot(gap, gap) < 1e-18
    };
    near(a.at, b.at) && a.axes().into_iter().zip(b.axes()).all(|(a, b)| near(a, b))
}

/// What a file says about products and where they lie.
struct Groups<'a> {
    file: &'a File<'a>,
    frame: &'a dyn Fn(u64) -> Read<Frame>,
    kinds: HashMap<&'static str, Vec<u64>>,
    products: Vec<Product>,
    /// The product of a definition and of a representation.
    of: HashMap<u64, usize>,
}

const DEFINITIONS: &str = "PRODUCT_DEFINITION";
const SHAPES: &str = "SHAPE_DEFINITION_REPRESENTATION";
const BESIDE: &str = "SHAPE_REPRESENTATION_RELATIONSHIP";
const PLACED: &str = "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION";
const HOLDS: &str = "SHAPE_REPRESENTATION";

impl Groups<'_> {
    fn ids(&self, kind: &str) -> Vec<u64> {
        self.kinds.get(kind).cloned().unwrap_or_default()
    }

    /// Goes through the file once and keeps the records that matter here.
    fn sort(&mut self) {
        for id in &self.file.order {
            let kind = match self.file.kind(*id).as_str() {
                DEFINITIONS | "PRODUCT_DEFINITION_WITH_ASSOCIATED_DOCUMENTS" => DEFINITIONS,
                SHAPES => SHAPES,
                BESIDE => BESIDE,
                PLACED => PLACED,
                own if own.ends_with(HOLDS) => HOLDS,
                _ => continue,
            };
            self.kinds.entry(kind).or_default().push(*id);
        }
    }

    fn definitions(&mut self) -> Read<()> {
        for id in self.ids(DEFINITIONS) {
            let formation = link(self.file.record(id)?.values(), 2, id)?;
            let product = link(self.file.record(formation)?.values(), 2, formation)?;
            let record = self.file.record(product)?;
            self.of.insert(id, self.products.len());
            self.products.push(Product {
                name: title(record.values().get(1..).unwrap_or_default()),
                ..Product::default()
            });
        }
        Ok(())
    }

    /// Finds the product of every representation.
    fn representations(&mut self) -> Read<()> {
        for id in self.ids(SHAPES) {
            let record = self.file.record(id)?;
            let shape = link(record.values(), 0, id)?;
            let shape = self.file.record(shape)?;
            let Some(definition) = shape.values().get(2).and_then(Value::link) else {
                continue;
            };
            if let Some(product) = self.of.get(&definition).copied() {
                self.of.insert(link(record.values(), 1, id)?, product);
            }
        }
        let beside: Vec<(u64, u64)> = self
            .ids(BESIDE)
            .into_iter()
            .map(|id| {
                let record = self.file.record(id)?;
                Ok((link(record.values(), 2, id)?, link(record.values(), 3, id)?))
            })
            .collect::<Read<_>>()?;
        for _ in 0..4 {
            for (one, two) in &beside {
                match (self.of.get(one).copied(), self.of.get(two).copied()) {
                    (Some(own), None) => self.of.insert(*two, own),
                    (None, Some(own)) => self.of.insert(*one, own),
                    _ => None,
                };
            }
        }
        Ok(())
    }

    /// The product of a representation, which gets one of its own when the file names none.
    fn product(&mut self, representation: u64) -> Read<usize> {
        if let Some(own) = self.of.get(&representation) {
            return Ok(*own);
        }
        let record = self.file.record(representation)?;
        self.products.push(Product {
            name: title(record.values()),
            ..Product::default()
        });
        self.of.insert(representation, self.products.len() - 1);
        Ok(self.products.len() - 1)
    }

    /// Fills the products with their bodies and with parts that a representation repeats.
    fn items(&mut self, bodies: &HashMap<u64, usize>) -> Read<()> {
        let mut own: Vec<(usize, usize)> = Vec::new();
        for id in self.ids(HOLDS) {
            let record = self.file.record(id)?;
            for item in links(list(record.values(), 1, id)?, id)? {
                if let Some(body) = bodies.get(&item) {
                    own.push((*body, self.product(id)?));
                } else if self.file.kind(item) == "MAPPED_ITEM" {
                    let mapped = self.file.record(item)?;
                    let map = link(mapped.values(), 1, item)?;
                    let target = link(mapped.values(), 2, item)?;
                    let map_record = self.file.record(map)?;
                    let own = Use {
                        name: title(mapped.values()),
                        product: self.product(link(map_record.values(), 1, map)?)?,
                        inside: (self.frame)(link(map_record.values(), 0, map)?)?,
                        outside: (self.frame)(target)?,
                    };
                    let product = self.product(id)?;
                    self.products[product].uses.push(own);
                }
            }
        }
        own.sort_unstable();
        own.dedup();
        for (body, product) in own {
            self.products[product].bodies.push(body);
        }
        Ok(())
    }

    fn placed(&mut self) -> Read<()> {
        for id in self.ids(PLACED) {
            let record = self.file.record(id)?;
            let relation = link(record.values(), 0, id)?;
            let shape = link(record.values(), 1, id)?;
            let usage = link(self.file.record(shape)?.values(), 2, shape)?;
            let own = self.file.record(usage)?;
            let whole = link(own.values(), 3, usage)?;
            let part = link(own.values(), 4, usage)?;
            let missing = || format!("the assembly step #{usage} names no part");
            let whole = *self.of.get(&whole).ok_or_else(missing)?;
            let part = *self.of.get(&part).ok_or_else(missing)?;
            let (inside, outside) = self.frames(relation, part, whole)?;
            self.products[whole].uses.push(Use {
                name: title(own.values().get(1..).unwrap_or_default()),
                product: part,
                inside,
                outside,
            });
        }
        Ok(())
    }

    fn frames(&self, id: u64, part: usize, whole: usize) -> Read<(Frame, Frame)> {
        let record: Record = self.file.record(id)?;
        let wrong = || format!("the assembly step #{id} has no placement");
        let sides = record
            .part("REPRESENTATION_RELATIONSHIP")
            .ok_or_else(wrong)?;
        let turn = record
            .part("REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION")
            .ok_or_else(wrong)?;
        let turn = link(turn, 0, id)?;
        let turn_record = self.file.record(turn)?;
        if turn_record.kind() != "ITEM_DEFINED_TRANSFORMATION" {
            return Err(wrong());
        }
        let first = (self.frame)(link(turn_record.values(), 2, turn)?)?;
        let second = (self.frame)(link(turn_record.values(), 3, turn)?)?;
        let one = self.of.get(&link(sides, 2, id)?).copied();
        let two = self.of.get(&link(sides, 3, id)?).copied();
        Ok(if one == Some(whole) && two == Some(part) {
            (second, first)
        } else {
            (first, second)
        })
    }
}

/// How a file puts its bodies together. Empty when it only lists them.
pub(crate) fn read(
    file: &File,
    bodies: &HashMap<u64, usize>,
    frame: &dyn Fn(u64) -> Read<Frame>,
) -> Read<Vec<Product>> {
    let mut groups = Groups {
        file,
        frame,
        kinds: HashMap::new(),
        products: Vec::new(),
        of: HashMap::new(),
    };
    groups.sort();
    groups.definitions()?;
    groups.representations()?;
    groups.items(bodies)?;
    groups.placed()?;
    let products = groups.products;
    if products.iter().all(|product| product.uses.is_empty()) {
        return Ok(Vec::new());
    }
    let held: usize = products.iter().map(|product| product.bodies.len()).sum();
    if held < bodies.len() {
        return Err("a body of the file belongs to no part".to_owned());
    }
    Ok(products)
}

/// The name of the first product that is part of no other one.
pub(crate) fn root(products: &[Product]) -> Option<String> {
    let mut uses = products.iter().flat_map(|product| &product.uses).peekable();
    uses.peek()?;
    let used: HashSet<usize> = uses.map(|own| own.product).collect();
    let mut tops = (0..products.len()).filter(|index| !used.contains(index));
    tops.next().map(|index| products[index].name.clone())
}
