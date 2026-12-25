//! Weights in the safetensors format.

use std::collections::BTreeMap;

use half::{bf16, f16};
use lattice_pack_sdk::{PackError, PackResult};
use serde::Deserialize;
use serde_json::{json, Value};

const MOST_HEAD: usize = 100 << 20;

#[derive(Deserialize)]
struct Place {
    dtype: String,
    shape: Vec<usize>,
    data_offsets: [usize; 2],
}

/// Named tensors, read when they are asked for.
pub struct Tensors<'a> {
    places: BTreeMap<String, (&'a [u8], Place)>,
    about: BTreeMap<String, String>,
}

fn wrong(text: impl Into<String>) -> PackError {
    PackError::invalid(text).at("/model")
}

impl<'a> Tensors<'a> {
    /// Several files belong together when a model is split.
    pub fn read(files: &[&'a [u8]]) -> PackResult<Self> {
        let mut places = BTreeMap::new();
        let mut about = BTreeMap::new();
        for file in files {
            let (size, rest) = file
                .split_first_chunk::<8>()
                .ok_or_else(|| wrong("this is not a safetensors file"))?;
            let size = usize::try_from(u64::from_le_bytes(*size)).unwrap_or(usize::MAX);
            if size > MOST_HEAD || size > rest.len() {
                return Err(wrong("this is not a safetensors file"));
            }
            let (head, data) = rest.split_at(size);
            let head: BTreeMap<String, Value> =
                serde_json::from_slice(head).map_err(|error| wrong(error.to_string()))?;
            for (name, value) in head {
                if name == "__metadata__" {
                    let own: BTreeMap<String, String> =
                        serde_json::from_value(value).map_err(|error| wrong(error.to_string()))?;
                    about.extend(own);
                    continue;
                }
                let place: Place =
                    serde_json::from_value(value).map_err(|error| wrong(error.to_string()))?;
                places.insert(name, (data, place));
            }
        }
        Ok(Self { places, about })
    }

    /// What a file says about itself.
    pub fn about(&self, key: &str) -> Option<&str> {
        self.about.get(key).map(String::as_str)
    }

    pub fn has(&self, name: &str) -> bool {
        self.places.contains_key(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.places.keys().map(String::as_str)
    }

    pub fn shape(&self, name: &str) -> Option<&[usize]> {
        self.places.get(name).map(|(_, place)| &place.shape[..])
    }

    pub fn get(&self, name: &str, shape: &[usize]) -> PackResult<Vec<f32>> {
        let (data, place) = self
            .places
            .get(name)
            .ok_or_else(|| wrong(format!("`{name}` is missing")))?;
        if place.shape != shape {
            let text = format!("`{name}` is {:?}, not {shape:?}", place.shape);
            return Err(wrong(text));
        }
        let [start, end] = place.data_offsets;
        let bytes = data
            .get(start..end)
            .ok_or_else(|| wrong(format!("`{name}` is cut off")))?;
        let pairs = || bytes.as_chunks::<2>().0.iter();
        let values: Vec<f32> = match place.dtype.as_str() {
            "F32" => bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|part| f32::from_le_bytes(*part))
                .collect(),
            "F16" => pairs()
                .map(|part| f16::from_le_bytes(*part).to_f32())
                .collect(),
            "BF16" => pairs()
                .map(|part| bf16::from_le_bytes(*part).to_f32())
                .collect(),
            other => return Err(wrong(format!("`{name}` has the type {other}"))),
        };
        if values.len() != shape.iter().product::<usize>() {
            return Err(wrong(format!("`{name}` is cut off")));
        }
        if values.iter().any(|value| !value.is_finite()) {
            return Err(wrong(format!("`{name}` holds values that are no numbers")));
        }
        Ok(values)
    }
}

/// Tensors by name, each with its shape.
pub type Named<'a> = BTreeMap<String, (Vec<usize>, &'a [f32])>;

/// How exactly a file keeps numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exact {
    Full,
    Half,
}

/// Writes tensors. The same ones always give the same bytes.
pub fn write(tensors: &Named<'_>, about: &Value, exact: Exact) -> Vec<u8> {
    let (kind, size) = match exact {
        Exact::Full => ("F32", 4),
        Exact::Half => ("F16", 2),
    };
    let mut head = serde_json::Map::new();
    head.insert("__metadata__".to_string(), about.clone());
    let mut start = 0;
    for (name, (shape, values)) in tensors {
        let end = start + values.len() * size;
        let place = json!({"dtype": kind, "shape": shape, "data_offsets": [start, end]});
        head.insert(name.clone(), place);
        start = end;
    }
    let mut text = Value::Object(head).to_string().into_bytes();
    text.resize(text.len().next_multiple_of(8), b' ');
    let mut file = (text.len() as u64).to_le_bytes().to_vec();
    file.append(&mut text);
    file.reserve(start);
    for (_, values) in tensors.values() {
        for value in *values {
            match exact {
                Exact::Full => file.extend_from_slice(&value.to_le_bytes()),
                Exact::Half => file.extend_from_slice(&f16::from_f32(*value).to_le_bytes()),
            }
        }
    }
    file
}
