//! Reads the triangles of a binary glTF file, and nothing else of it.

use std::fmt;

use serde_json::Value;

const MAGIC: u32 = 0x4654_6C67;
const JSON: u32 = 0x4E4F_534A;
const BINARY: u32 = 0x004E_4942;
const SHORT: u64 = 5123;
const INT: u64 = 5125;
const FLOAT: u64 = 5126;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Corner {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    /// Linear light.
    pub colour: [f32; 3],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub(crate) corners: Vec<Corner>,
    pub(crate) indices: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Broken;

impl fmt::Display for Broken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the model is not a binary glTF file of this kind")
    }
}

impl std::error::Error for Broken {}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn number(value: &Value) -> Option<usize> {
    value.as_u64()?.try_into().ok()
}

/// The first chunk of a kind.
fn chunk(file: &[u8], kind: u32) -> Option<&[u8]> {
    let mut at = 12;
    loop {
        let long = word(file, at)? as usize;
        let start = at + 8;
        let body = file.get(start..start.checked_add(long)?)?;
        if word(file, at + 4)? == kind {
            return Some(body);
        }
        at = start + long;
    }
}

struct File<'a> {
    head: Value,
    body: &'a [u8],
}

impl File<'_> {
    /// The bytes of each element of an accessor.
    fn elements(&self, accessor: &Value, kind: &str, size: usize) -> Option<Vec<&[u8]>> {
        if accessor["type"] != kind {
            return None;
        }
        let view = &self.head["bufferViews"][number(&accessor["bufferView"])?];
        let start =
            number(&view["byteOffset"]).unwrap_or(0) + number(&accessor["byteOffset"]).unwrap_or(0);
        let stride = number(&view["byteStride"]).unwrap_or(size);
        (0..number(&accessor["count"])?)
            .map(|at| {
                let from = at.checked_mul(stride)?.checked_add(start)?;
                self.body.get(from..from.checked_add(size)?)
            })
            .collect()
    }

    fn vectors(&self, accessor: &Value) -> Option<Vec<[f32; 3]>> {
        let accessor = &self.head["accessors"][number(accessor)?];
        if accessor["componentType"] != FLOAT {
            return None;
        }
        let read = |bytes: &[u8]| {
            let part = |at| word(bytes, at).map(f32::from_bits);
            Some([part(0)?, part(4)?, part(8)?])
        };
        self.elements(accessor, "VEC3", 12)?
            .into_iter()
            .map(read)
            .collect()
    }

    fn indices(&self, accessor: &Value) -> Option<Vec<u32>> {
        let accessor = &self.head["accessors"][number(accessor)?];
        match accessor["componentType"].as_u64()? {
            SHORT => Some(
                self.elements(accessor, "SCALAR", 2)?
                    .into_iter()
                    .map(|bytes| u32::from(bytes[0]) | u32::from(bytes[1]) << 8)
                    .collect(),
            ),
            INT => self
                .elements(accessor, "SCALAR", 4)?
                .into_iter()
                .map(|bytes| word(bytes, 0))
                .collect(),
            _ => None,
        }
    }

    fn colour(&self, primitive: &Value) -> [f32; 3] {
        let material = number(&primitive["material"]).map(|at| &self.head["materials"][at]);
        let factor = material.map(|it| &it["pbrMetallicRoughness"]["baseColorFactor"]);
        std::array::from_fn(|part| {
            factor
                .and_then(|factor| factor[part].as_f64())
                .map_or(0.8, |value| value as f32)
        })
    }
}

impl Model {
    pub fn read(file: &[u8]) -> Result<Self, Broken> {
        Self::parse(file).ok_or(Broken)
    }

    fn parse(file: &[u8]) -> Option<Self> {
        if word(file, 0)? != MAGIC {
            return None;
        }
        let file = File {
            head: serde_json::from_slice(chunk(file, JSON)?).ok()?,
            body: chunk(file, BINARY)?,
        };
        let mut model = Self::default();
        for mesh in file.head["meshes"].as_array()? {
            for primitive in mesh["primitives"].as_array()? {
                let positions = file.vectors(&primitive["attributes"]["POSITION"])?;
                let normals = file.vectors(&primitive["attributes"]["NORMAL"])?;
                let indices = file.indices(&primitive["indices"])?;
                let known = positions.len() == normals.len()
                    && indices.iter().all(|at| (*at as usize) < positions.len());
                if !known {
                    return None;
                }
                let first = u32::try_from(model.corners.len()).ok()?;
                let colour = file.colour(primitive);
                model.indices.extend(indices.iter().map(|at| first + at));
                model.corners.extend(positions.into_iter().zip(normals).map(
                    |(position, normal)| Corner {
                        position,
                        normal,
                        colour,
                    },
                ));
            }
        }
        Some(model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BRAIN: &[u8] = include_bytes!("../../../frontend/src/assets/spatial/brain-core.glb");

    #[test]
    fn the_brain_of_web_studio_can_be_read() {
        let model = Model::read(BRAIN).unwrap();
        assert_eq!(model.corners.len(), 168 + 2 * 3696 + 8 * 132);
        assert!(model.indices.len() > 30_000 && model.indices.len().is_multiple_of(3));
        assert!(model.corners.iter().all(|corner| {
            let [x, y, z] = corner.normal;
            ((x * x + y * y + z * z).sqrt() - 1.0).abs() < 0.01
        }));
    }

    #[test]
    fn a_cut_file_is_refused() {
        for end in (0..BRAIN.len()).step_by(4093) {
            assert_eq!(Model::read(&BRAIN[..end]), Err(Broken));
        }
    }
}
