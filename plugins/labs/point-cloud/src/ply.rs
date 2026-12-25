//! PLY files, as text or binary: points, and meshes with their triangles.

use std::cell::Cell;

use crate::surface::{Surface, Walked, MOST_CORNERS};
use crate::{Format, Paint, Point, Problem, Source, PIECE};

const MOST_HEADER: u64 = 64 * 1024;
/// Most corners of one face.
const MOST_SIDES: f64 = 4_096.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Kind {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return None,
        })
    }

    fn width(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// The value of bytes that stand from the lowest to the highest.
    fn value(self, bytes: [u8; 8]) -> f64 {
        let [a, b, c, d, ..] = bytes;
        match self {
            Self::I8 => f64::from(i8::from_le_bytes([a])),
            Self::U8 => f64::from(a),
            Self::I16 => f64::from(i16::from_le_bytes([a, b])),
            Self::U16 => f64::from(u16::from_le_bytes([a, b])),
            Self::I32 => f64::from(i32::from_le_bytes([a, b, c, d])),
            Self::U32 => f64::from(u32::from_le_bytes([a, b, c, d])),
            Self::F32 => f64::from(f32::from_le_bytes([a, b, c, d])),
            Self::F64 => f64::from_le_bytes(bytes),
        }
    }
}

/// What a value of a point means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    At(usize),
    Colour(usize),
    Intensity,
    Class,
    Corners,
    Other,
}

impl Part {
    fn named(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "x" => Self::At(0),
            "y" => Self::At(1),
            "z" => Self::At(2),
            "red" | "r" | "diffuse_red" => Self::Colour(0),
            "green" | "g" | "diffuse_green" => Self::Colour(1),
            "blue" | "b" | "diffuse_blue" => Self::Colour(2),
            "intensity" | "scalar_intensity" | "reflectance" => Self::Intensity,
            "class" | "classification" | "scalar_classification" | "label" => Self::Class,
            "vertex_indices" | "vertex_index" => Self::Corners,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Property {
    part: Part,
    kind: Kind,
    /// Kind of the length, when the property is a list.
    list: Option<Kind>,
}

#[derive(Debug)]
struct Element {
    name: String,
    count: u64,
    properties: Vec<Property>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Text,
    Little,
    Big,
}

/// An opened PLY file.
#[derive(Debug)]
pub struct Ply {
    encoding: Encoding,
    start: u64,
    elements: Vec<Element>,
    paint: Paint,
    surface: Option<Surface>,
}

/// Walks through the values of a file from one end to the other.
struct Values<'a> {
    source: &'a dyn Source,
    encoding: Encoding,
    held: Vec<u8>,
    at: usize,
    next: u64,
}

impl Values<'_> {
    fn fill(&mut self) -> Result<bool, Problem> {
        let more = (self.source.size() - self.next).min(PIECE as u64) as usize;
        if more == 0 {
            return Ok(false);
        }
        self.held.drain(..self.at);
        self.at = 0;
        self.held.extend(self.source.read(self.next, more)?);
        self.next += more as u64;
        Ok(true)
    }

    fn value(&mut self, kind: Kind) -> Result<f64, Problem> {
        if self.encoding == Encoding::Text {
            return self.text();
        }
        let width = kind.width();
        if self.held.len() - self.at < width && !(self.fill()? && self.held.len() >= width) {
            return Err(Problem::Damaged("it ends too early"));
        }
        let mut bytes = [0; 8];
        bytes[..width].copy_from_slice(&self.held[self.at..self.at + width]);
        if self.encoding == Encoding::Big {
            bytes[..width].reverse();
        }
        self.at += width;
        Ok(kind.value(bytes))
    }

    fn text(&mut self) -> Result<f64, Problem> {
        loop {
            let rest = &self.held[self.at..];
            let from = rest
                .iter()
                .position(|byte| !byte.is_ascii_whitespace())
                .unwrap_or(rest.len());
            let length = rest[from..].iter().position(u8::is_ascii_whitespace);
            let end = length.map_or(rest.len(), |length| from + length);
            if length.is_none() && self.fill()? {
                continue;
            }
            if from == end {
                return Err(Problem::Damaged("it ends too early"));
            }
            let value = std::str::from_utf8(&self.held[self.at + from..self.at + end])
                .ok()
                .and_then(|word| word.parse().ok())
                .ok_or(Problem::Damaged("a value is no number"))?;
            self.at += end;
            return Ok(value);
        }
    }
}

fn shade(value: f64, kind: Kind) -> u8 {
    let value = match kind {
        Kind::F32 | Kind::F64 => value * 255.0,
        Kind::U16 | Kind::I16 => value / 257.0,
        _ => value,
    };
    value.round().clamp(0.0, 255.0) as u8
}

fn strength(value: f64, kind: Kind) -> u16 {
    let float = matches!(kind, Kind::F32 | Kind::F64);
    let value = if float && value <= 1.0 {
        value * 65_535.0
    } else {
        value
    };
    value.round().clamp(0.0, 65_535.0) as u16
}

fn header(source: &dyn Source) -> Result<(String, u64), Problem> {
    const END: &[u8] = b"end_header";
    let bytes = source.read(0, source.size().min(MOST_HEADER) as usize)?;
    let at = bytes
        .windows(END.len())
        .position(|part| part == END)
        .ok_or(Problem::Damaged("its header does not end"))?;
    let after = at
        + bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .ok_or(Problem::Damaged("its header does not end"))?;
    Ok((
        String::from_utf8_lossy(&bytes[..at]).into_owned(),
        after as u64 + 1,
    ))
}

impl Ply {
    pub fn open(source: &dyn Source) -> Result<Self, Problem> {
        const BROKEN: Problem = Problem::Damaged("its header cannot be read");
        let (text, start) = header(source)?;
        let mut encoding = None;
        let mut elements: Vec<Element> = Vec::new();
        for line in text.lines().skip(1) {
            let words: Vec<&str> = line.split_ascii_whitespace().collect();
            match words[..] {
                ["format", name, "1.0"] => {
                    encoding = Some(match name {
                        "ascii" => Encoding::Text,
                        "binary_little_endian" => Encoding::Little,
                        "binary_big_endian" => Encoding::Big,
                        _ => return Err(BROKEN),
                    });
                }
                ["element", name, count] => elements.push(Element {
                    name: name.into(),
                    count: count.parse().map_err(|_| BROKEN)?,
                    properties: Vec::new(),
                }),
                ["property", "list", length, kind, name] => {
                    let element = elements.last_mut().ok_or(BROKEN)?;
                    element.properties.push(Property {
                        part: Part::named(name),
                        kind: Kind::named(kind).ok_or(BROKEN)?,
                        list: Some(Kind::named(length).ok_or(BROKEN)?),
                    });
                }
                ["property", kind, name] => {
                    let element = elements.last_mut().ok_or(BROKEN)?;
                    element.properties.push(Property {
                        part: Part::named(name),
                        kind: Kind::named(kind).ok_or(BROKEN)?,
                        list: None,
                    });
                }
                [] | ["comment" | "obj_info", ..] => {}
                _ => return Err(BROKEN),
            }
        }
        let place = |name: &str| elements.iter().position(|element| element.name == name);
        let corners = place("vertex").ok_or(Problem::Empty)?;
        let has = |part| {
            elements[corners]
                .properties
                .iter()
                .any(|property| property.part == part && property.list.is_none())
        };
        if !(0..3).all(|axis| has(Part::At(axis))) {
            return Err(Problem::Damaged("its points have no x, y and z"));
        }
        let paint = if (0..3).all(|part| has(Part::Colour(part))) {
            Paint::Colour
        } else if has(Part::Intensity) {
            Paint::Intensity
        } else {
            Paint::Plain
        };
        let meshed = place("face").is_some_and(|face| {
            face > corners
                && elements[face].count > 0
                && elements[corners].count <= MOST_CORNERS
                && elements[face]
                    .properties
                    .iter()
                    .any(|property| property.part == Part::Corners && property.list.is_some())
        });
        let mut ply = Self {
            encoding: encoding.ok_or(BROKEN)?,
            start,
            elements,
            paint,
            surface: None,
        };
        if meshed {
            let mut surface = Surface::default();
            let mut values = ply.values(source);
            ply.points(&mut values, &mut |point| {
                surface.add_corner(&point);
                Ok(())
            })?;
            ply.triangles(&mut values, &mut |triangle| surface.measure(triangle))?;
            surface.measured();
            ply.surface = Some(surface);
        }
        Ok(ply)
    }

    fn values<'a>(&self, source: &'a dyn Source) -> Values<'a> {
        Values {
            source,
            encoding: self.encoding,
            held: Vec::new(),
            at: 0,
            next: self.start,
        }
    }

    /// Reads up to and with the points.
    fn points(
        &self,
        values: &mut Values<'_>,
        each: &mut dyn FnMut(Point) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        for element in &self.elements {
            let wanted = element.name == "vertex";
            for _ in 0..element.count {
                let point = Self::item(element, values, &mut |_| {})?;
                if wanted {
                    each(point)?;
                }
            }
            if wanted {
                break;
            }
        }
        Ok(())
    }

    /// Reads on from the points up to and with the faces.
    fn triangles(
        &self,
        values: &mut Values<'_>,
        each: &mut dyn FnMut([u32; 3]) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        let mut after = self
            .elements
            .iter()
            .skip_while(|element| element.name != "vertex");
        after.next();
        for element in after {
            let wanted = element.name == "face";
            for _ in 0..element.count {
                let mut fan = [0; 2];
                let mut seen = 0;
                let broken = Cell::new(Ok(()));
                Self::item(element, values, &mut |corner| {
                    if wanted && seen >= 2 {
                        let answer = each([fan[0], fan[1], corner]);
                        if answer.is_err() {
                            broken.set(answer);
                        }
                    }
                    if seen == 0 {
                        fan[0] = corner;
                    } else {
                        fan[1] = corner;
                    }
                    seen += 1;
                })?;
                broken.into_inner()?;
            }
            if wanted {
                break;
            }
        }
        Ok(())
    }

    /// Reads one item. The corners of a face are handed over one by one.
    fn item(
        element: &Element,
        values: &mut Values<'_>,
        corner: &mut dyn FnMut(u32),
    ) -> Result<Point, Problem> {
        let mut point = Point {
            at: [0.0; 3],
            colour: [0; 3],
            intensity: 0,
            class: 0,
        };
        for property in &element.properties {
            if let Some(kind) = property.list {
                let length = values.value(kind)?;
                if !(0.0..=MOST_SIDES).contains(&length) {
                    return Err(Problem::Damaged("a list has an impossible length"));
                }
                for _ in 0..length as u32 {
                    let value = values.value(property.kind)?;
                    if property.part == Part::Corners {
                        if !(0.0..=f64::from(u32::MAX)).contains(&value) {
                            return Err(Problem::Damaged(
                                "a triangle has a corner that does not exist",
                            ));
                        }
                        corner(value as u32);
                    }
                }
                continue;
            }
            let value = values.value(property.kind)?;
            match property.part {
                Part::At(axis) => point.at[axis] = value,
                Part::Colour(part) => point.colour[part] = shade(value, property.kind),
                Part::Intensity => point.intensity = strength(value, property.kind),
                Part::Class => point.class = value.clamp(0.0, 255.0) as u8,
                Part::Corners | Part::Other => {}
            }
        }
        Ok(point)
    }
}

impl Format for Ply {
    fn name(&self) -> String {
        match self.encoding {
            Encoding::Text => "PLY, text",
            Encoding::Little => "PLY, binary",
            Encoding::Big => "PLY, binary, big-endian",
        }
        .into()
    }

    fn paint(&self) -> Paint {
        self.paint
    }

    fn step(&self) -> Option<f64> {
        None
    }

    fn surface(&self) -> (u64, u64) {
        self.surface
            .as_ref()
            .map_or((0, 0), |surface| (surface.triangles, surface.laid))
    }

    fn walk(
        &self,
        source: &dyn Source,
        each: &mut dyn FnMut(Point) -> Result<(), Problem>,
    ) -> Result<(), Problem> {
        let mut values = self.values(source);
        self.points(&mut values, each)?;
        let Some(surface) = self.surface.as_ref().filter(|surface| surface.laid > 0) else {
            return Ok(());
        };
        let mut walked = Walked::default();
        self.triangles(&mut values, &mut |triangle| {
            surface.lay(&mut walked, triangle, each)
        })
    }
}

/// Writes points as a binary PLY file, with their places as they are in the world.
pub struct Writer {
    bytes: Vec<u8>,
    paint: Paint,
}

impl Writer {
    pub fn new(paint: Paint, count: usize) -> Self {
        let mut head = format!(
            "ply\nformat binary_little_endian 1.0\nelement vertex {count}\n\
             property double x\nproperty double y\nproperty double z\n"
        );
        head.push_str(match paint {
            Paint::Colour => "property uchar red\nproperty uchar green\nproperty uchar blue\n",
            Paint::Intensity => "property ushort intensity\n",
            Paint::Plain => "",
        });
        head.push_str("property uchar classification\nend_header\n");
        let mut bytes = Vec::with_capacity(head.len() + count * 28);
        bytes.extend_from_slice(head.as_bytes());
        Self { bytes, paint }
    }

    pub fn add(&mut self, at: [f64; 3], [a, b, c, class]: [u8; 4]) {
        for value in at {
            self.bytes.extend_from_slice(&value.to_le_bytes());
        }
        match self.paint {
            Paint::Colour => self.bytes.extend_from_slice(&[a, b, c, class]),
            Paint::Intensity => self.bytes.extend_from_slice(&[a, b, class]),
            Paint::Plain => self.bytes.push(class),
        }
    }

    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}
