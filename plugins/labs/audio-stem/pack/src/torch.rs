//! Weights as PyTorch saves them.
//!
//! Such a file is a small program that builds the weights. Here it is only read: it may name
//! tensors, lists and texts, and anything else in it is refused, so that a file can never run code.

use std::collections::BTreeMap;
use std::rc::Rc;

use half::f16;
use lattice_pack_sdk::{PackError, PackResult};
use small_model::files::Source;

const MAGIC: [u8; 10] = [0x6c, 0xfc, 0x9c, 0x46, 0xf9, 0x20, 0x6a, 0xa8, 0x50, 0x19];
const MOST_STEPS: usize = 1 << 20;

fn wrong(text: impl Into<String>) -> PackError {
    PackError::invalid(text).at("/model")
}

#[derive(Debug, Clone)]
struct Tensor {
    kind: Rc<str>,
    key: Rc<str>,
    start: usize,
    shape: Vec<usize>,
}

#[derive(Debug, Clone)]
enum Value {
    Nothing,
    Number(i64),
    Text(Rc<str>),
    List(Rc<Vec<Value>>),
    Pairs(Rc<Vec<(Value, Value)>>),
    Name(Rc<str>),
    /// Something that is only named. Nothing is ever made of it.
    Dull,
    Tensor(Rc<Tensor>),
}

impl Value {
    fn text(&self) -> PackResult<Rc<str>> {
        match self {
            Self::Text(text) => Ok(text.clone()),
            _ => Err(wrong("the file is damaged")),
        }
    }

    fn list(&self) -> PackResult<&[Value]> {
        match self {
            Self::List(list) => Ok(list),
            _ => Err(wrong("the file is damaged")),
        }
    }

    fn size(&self) -> PackResult<usize> {
        match self {
            Self::Number(number) => usize::try_from(*number).map_err(|_| wrong("a size is wrong")),
            _ => Err(wrong("the file is damaged")),
        }
    }
}

/// What a file may name. Anything else could be a way to run code.
fn known(name: String) -> PackResult<Value> {
    let builds = matches!(
        &name[..],
        "collections OrderedDict"
            | "torch._utils _rebuild_parameter"
            | "torch._utils _rebuild_tensor_v2"
    );
    let dull = matches!(
        &name[..],
        "demucs.htdemucs HTDemucs"
            | "fractions Fraction"
            | "numpy dtype"
            | "numpy.core.multiarray scalar"
            | "_codecs encode"
    );
    if dull {
        return Ok(Value::Dull);
    }
    if builds || (name.starts_with("torch ") && name.ends_with("Storage")) {
        return Ok(Value::Name(name.into()));
    }
    let text = format!("the file holds more than weights: `{name}`");
    Err(wrong(text))
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    stack: Vec<Value>,
    marks: Vec<usize>,
    memory: BTreeMap<u32, Value>,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            at: 0,
            stack: Vec::new(),
            marks: Vec::new(),
            memory: BTreeMap::new(),
        }
    }

    fn take(&mut self, size: usize) -> PackResult<&'a [u8]> {
        let part = self.at.checked_add(size);
        let part = part.and_then(|end| self.bytes.get(self.at..end));
        self.at += size;
        part.ok_or_else(|| wrong("the file is cut off"))
    }

    fn number(&mut self, size: usize) -> PackResult<u64> {
        let bytes = self.take(size)?;
        let add = |sum: u64, byte: &u8| (sum << 8) | u64::from(*byte);
        Ok(bytes.iter().rev().fold(0, add))
    }

    fn line(&mut self) -> PackResult<&'a str> {
        let rest = self.bytes.get(self.at..).unwrap_or_default();
        let end = rest.iter().position(|byte| *byte == b'\n');
        let end = end.ok_or_else(|| wrong("the file is cut off"))?;
        let line = self.take(end)?;
        self.at += 1;
        std::str::from_utf8(line).map_err(|_| wrong("the file is damaged"))
    }

    fn words(&mut self, size: usize) -> PackResult<Value> {
        let text = std::str::from_utf8(self.take(size)?);
        Ok(Value::Text(
            text.map_err(|_| wrong("the file is damaged"))?.into(),
        ))
    }

    fn pop(&mut self) -> PackResult<Value> {
        self.stack.pop().ok_or_else(|| wrong("the file is damaged"))
    }

    fn since_mark(&mut self) -> PackResult<Vec<Value>> {
        let mark = self.marks.pop();
        let mark = mark.filter(|mark| *mark <= self.stack.len());
        Ok(self
            .stack
            .split_off(mark.ok_or_else(|| wrong("the file is damaged"))?))
    }

    fn keep(&mut self, place: u32) -> PackResult<()> {
        let top = self.stack.last().cloned();
        let top = top.ok_or_else(|| wrong("the file is damaged"))?;
        self.memory.insert(place, top);
        Ok(())
    }

    fn recall(&mut self, place: u32) -> PackResult<()> {
        let value = self.memory.get(&place).cloned();
        self.stack
            .push(value.ok_or_else(|| wrong("the file is damaged"))?);
        Ok(())
    }

    fn tuple(&mut self, size: usize) -> PackResult<()> {
        let start = self.stack.len().checked_sub(size);
        let list = self
            .stack
            .split_off(start.ok_or_else(|| wrong("the file is damaged"))?);
        self.stack.push(Value::List(Rc::new(list)));
        Ok(())
    }

    fn put(&mut self, new: Vec<Value>) -> PackResult<()> {
        match self.stack.last_mut() {
            Some(Value::Pairs(pairs)) => {
                let pair = |pair: &[Value; 2]| (pair[0].clone(), pair[1].clone());
                Rc::make_mut(pairs).extend(new.as_chunks::<2>().0.iter().map(pair));
                Ok(())
            }
            Some(Value::List(list)) => {
                Rc::make_mut(list).extend(new);
                Ok(())
            }
            _ => Err(wrong("the file is damaged")),
        }
    }

    /// Something the file wants to have called. Only what builds tensors is known.
    fn call(&mut self) -> PackResult<()> {
        let given = self.pop()?;
        let given = given.list()?;
        let name = match self.pop()? {
            Value::Name(name) => name,
            Value::Dull => {
                self.stack.push(Value::Dull);
                return Ok(());
            }
            _ => return Err(wrong("the file is damaged")),
        };
        let made = match (&*name, given) {
            ("collections OrderedDict", []) => Value::Pairs(Rc::default()),
            ("torch._utils _rebuild_parameter", [tensor @ Value::Tensor(_), ..]) => tensor.clone(),
            ("torch._utils _rebuild_tensor_v2", [place, start, shape, steps, ..]) => {
                let place = place.list()?;
                let [_, Value::Name(kind), key, ..] = place else {
                    return Err(wrong("the file is damaged"));
                };
                let sizes = |value: &Value| -> PackResult<Vec<usize>> {
                    value.list()?.iter().map(Value::size).collect()
                };
                let (shape, steps) = (sizes(shape)?, sizes(steps)?);
                let mut step = 1_usize;
                for (size, own) in shape.iter().zip(&steps).rev() {
                    if *own != step && *size > 1 {
                        return Err(wrong("the weights are not in one piece"));
                    }
                    step = step.saturating_mul(*size);
                }
                Value::Tensor(Rc::new(Tensor {
                    kind: kind.clone(),
                    key: key.text()?,
                    start: start.size()?,
                    shape,
                }))
            }
            _ => return Err(wrong("the file is damaged")),
        };
        self.stack.push(made);
        Ok(())
    }

    fn run(&mut self) -> PackResult<Value> {
        self.stack.clear();
        self.marks.clear();
        self.memory.clear();
        for _ in 0..MOST_STEPS {
            let step = self.take(1)?[0];
            match step {
                0x80 => drop(self.take(1)?),
                0x95 => drop(self.take(8)?),
                b'(' => self.marks.push(self.stack.len()),
                b'.' => return self.pop(),
                b'N' => self.stack.push(Value::Nothing),
                0x88 | 0x89 => self.stack.push(Value::Number(i64::from(step == 0x88))),
                b'K' | b'M' => {
                    let size = if step == b'K' { 1 } else { 2 };
                    let number = self.number(size)? as i64;
                    self.stack.push(Value::Number(number));
                }
                b'J' => {
                    let number = self.number(4)? as u32;
                    self.stack.push(Value::Number(i64::from(number as i32)));
                }
                b'G' => {
                    self.take(8)?;
                    self.stack.push(Value::Nothing);
                }
                0x8a => {
                    let size = self.number(1)? as usize;
                    let long = self.take(size)?;
                    let mut whole = [0; 8];
                    let known = size.min(8);
                    whole[..known].copy_from_slice(&long[..known]);
                    self.stack.push(Value::Number(i64::from_le_bytes(whole)));
                }
                b'X' | b'T' | 0x8c | b'U' => {
                    let bytes = if matches!(step, b'X' | b'T') { 4 } else { 1 };
                    let size = self.number(bytes)? as usize;
                    let text = self.words(size)?;
                    self.stack.push(text);
                }
                b'c' => {
                    let name = format!("{} {}", self.line()?, self.line()?);
                    self.stack.push(known(name)?);
                }
                0x93 => {
                    let (name, from) = (self.pop()?.text()?, self.pop()?.text()?);
                    self.stack
                        .push(Value::Name(format!("{from} {name}").into()));
                }
                b'q' | b'r' => {
                    let size = if step == b'q' { 1 } else { 4 };
                    let place = self.number(size)? as u32;
                    self.keep(place)?;
                }
                0x94 => self.keep(self.memory.len() as u32)?,
                b'h' | b'j' => {
                    let size = if step == b'h' { 1 } else { 4 };
                    let place = self.number(size)? as u32;
                    self.recall(place)?;
                }
                b'}' => self.stack.push(Value::Pairs(Rc::default())),
                b']' | b')' => self.stack.push(Value::List(Rc::default())),
                0x85..=0x87 => self.tuple(usize::from(step - 0x84))?,
                b't' => {
                    let list = self.since_mark()?;
                    self.stack.push(Value::List(Rc::new(list)));
                }
                b's' => {
                    let (value, key) = (self.pop()?, self.pop()?);
                    self.put(vec![key, value])?;
                }
                b'a' => {
                    let value = self.pop()?;
                    self.put(vec![value])?;
                }
                b'u' | b'e' => {
                    let new = self.since_mark()?;
                    self.put(new)?;
                }
                // WHY: only the version numbers of the parts come this way, and nothing needs them.
                b'b' => drop(self.pop()?),
                // WHY: the place of the numbers stays as it is written until a tensor asks for it.
                b'Q' => {}
                b'R' => self.call()?,
                other => {
                    return Err(wrong(format!(
                        "the file holds an unknown step {other:#04x}"
                    )))
                }
            }
        }
        Err(wrong("the file is too long"))
    }
}

/// Files inside a ZIP file that are not packed.
fn entries(bytes: &[u8]) -> PackResult<BTreeMap<String, &[u8]>> {
    let damaged = || wrong("the file is cut off");
    let least = bytes.len().saturating_sub(66_000);
    let end = bytes[least..]
        .windows(4)
        .rposition(|part| part == b"PK\x05\x06")
        .ok_or_else(damaged)?;
    let mut reader = Reader::new(bytes);
    reader.at = least + end + 10;
    let count = reader.number(2)?;
    reader.take(4)?;
    reader.at = reader.number(4)? as usize;
    let mut found = BTreeMap::new();
    for _ in 0..count {
        reader.take(10)?;
        let packed = reader.number(2)? != 0;
        reader.take(12)?;
        let size = reader.number(4)? as usize;
        let (name, more, note) = (reader.number(2)?, reader.number(2)?, reader.number(2)?);
        reader.take(8)?;
        let place = reader.number(4)? as usize;
        let name = String::from_utf8_lossy(reader.take(name as usize)?).into_owned();
        reader.take((more + note) as usize)?;
        let mut own = Reader::new(bytes);
        own.at = place.saturating_add(26);
        let skipped = own.number(2)? + own.number(2)?;
        own.take(skipped as usize)?;
        if packed {
            return Err(wrong("the weights are packed in a way that is not known"));
        }
        found.insert(name, own.take(size)?);
    }
    Ok(found)
}

fn numbers(kind: &str, bytes: &[u8], tensor: &Tensor) -> PackResult<Vec<f32>> {
    let whole = tensor.shape.iter();
    let count = whole.fold(1_usize, |count, size| count.saturating_mul(*size));
    let size = match kind {
        "torch FloatStorage" => 4,
        "torch DoubleStorage" => 8,
        "torch HalfStorage" => 2,
        _ => return Err(wrong(format!("weights of the kind `{kind}` are not known"))),
    };
    let start = tensor.start.checked_mul(size);
    let part = start
        .zip(count.checked_mul(size))
        .and_then(|(start, size)| {
            let end = start.checked_add(size)?;
            bytes.get(start..end)
        });
    let part = part.ok_or_else(|| wrong("the file is cut off"))?;
    let values: Vec<f32> = match size {
        2 => {
            let parts = part.as_chunks::<2>().0.iter();
            parts
                .map(|part| f16::from_le_bytes(*part).to_f32())
                .collect()
        }
        4 => {
            let parts = part.as_chunks::<4>().0.iter();
            parts.map(|part| f32::from_le_bytes(*part)).collect()
        }
        _ => {
            let parts = part.as_chunks::<8>().0.iter();
            parts.map(|part| f64::from_le_bytes(*part) as f32).collect()
        }
    };
    if values.iter().any(|value| !value.is_finite()) {
        return Err(wrong("the weights hold values that are no numbers"));
    }
    Ok(values)
}

/// Named tensors of a file.
#[derive(Debug)]
pub struct Saved {
    tensors: BTreeMap<String, (Vec<usize>, Vec<f32>)>,
}

impl Saved {
    /// Whether these are the first bytes of such a file.
    pub fn is(bytes: &[u8]) -> bool {
        bytes.starts_with(b"PK\x03\x04") || bytes.get(4..14) == Some(&MAGIC)
    }

    pub fn read(bytes: &[u8]) -> PackResult<Self> {
        let (told, parts) = if bytes.starts_with(b"PK") {
            let files = entries(bytes)?;
            let mut inside = files.iter().filter_map(|(name, bytes)| {
                let folder = name.strip_suffix("data.pkl")?;
                Some((folder.to_string(), *bytes))
            });
            let (folder, program) = inside
                .next()
                .ok_or_else(|| wrong("the file holds no weights"))?;
            let told = Reader::new(program).run()?;
            let place = format!("{folder}data/");
            let own = files.iter().filter_map(|(name, bytes)| {
                Some((name.strip_prefix(&place)?.to_string(), (0, *bytes)))
            });
            (told, own.collect())
        } else {
            older(bytes)?
        };
        let Value::Pairs(mut pairs) = told else {
            return Err(wrong("the file holds no weights"));
        };
        // WHY: some models are kept beside a note on how they were taught, under this name.
        let inside = pairs.iter().find_map(|(name, value)| match (name, value) {
            (Value::Text(name), Value::Pairs(inside)) if &**name == "state" => Some(inside.clone()),
            _ => None,
        });
        if let Some(inside) = inside {
            pairs = inside;
        }
        let mut tensors = BTreeMap::new();
        for (name, value) in pairs.iter() {
            let Value::Tensor(tensor) = value else {
                continue;
            };
            let kinds = [
                "torch FloatStorage",
                "torch DoubleStorage",
                "torch HalfStorage",
            ];
            if !kinds.contains(&&*tensor.kind) {
                continue;
            }
            let (_, bytes) = parts
                .get(&*tensor.key)
                .ok_or_else(|| wrong("the file is cut off"))?;
            let values = numbers(&tensor.kind, bytes, tensor)?;
            tensors.insert(name.text()?.to_string(), (tensor.shape.clone(), values));
        }
        Ok(Self { tensors })
    }

    /// How many numbers all tensors hold.
    pub fn count(&self) -> usize {
        self.tensors.values().map(|(_, values)| values.len()).sum()
    }

    pub fn shape(&self, name: &str) -> Option<&[usize]> {
        self.tensors.get(name).map(|(shape, _)| &shape[..])
    }
}

type Parts<'a> = BTreeMap<String, (usize, &'a [u8])>;

/// The form from before 2020: programs one after the other, then the numbers.
fn older(bytes: &[u8]) -> PackResult<(Value, Parts<'_>)> {
    let mut reader = Reader::new(bytes);
    for _ in 0..3 {
        reader.run()?;
    }
    let told = reader.run()?;
    let keys = reader.run()?;
    let Value::Pairs(pairs) = &told else {
        return Err(wrong("the file holds no weights"));
    };
    let mut kinds = BTreeMap::new();
    for (_, value) in pairs.iter() {
        if let Value::Tensor(tensor) = value {
            kinds.insert(tensor.key.to_string(), tensor.kind.clone());
        }
    }
    let mut parts = BTreeMap::new();
    for key in keys.list()? {
        let key = key.text()?.to_string();
        let count = reader.number(8)? as usize;
        let size = match kinds.get(&key).map(|kind| &**kind) {
            Some("torch FloatStorage" | "torch IntStorage") => 4,
            Some("torch DoubleStorage" | "torch LongStorage") => 8,
            Some("torch HalfStorage") => 2,
            _ => return Err(wrong("the file holds numbers of an unknown kind")),
        };
        let whole = count.checked_mul(size);
        let own = reader.take(whole.ok_or_else(|| wrong("the file is cut off"))?)?;
        parts.insert(key, (count, own));
    }
    Ok((told, parts))
}

impl Source for Saved {
    fn has(&self, name: &str) -> bool {
        self.tensors.contains_key(name)
    }

    fn get(&self, name: &str, shape: &[usize]) -> PackResult<Vec<f32>> {
        let (own, values) = self
            .tensors
            .get(name)
            .ok_or_else(|| wrong(format!("`{name}` is missing")))?;
        if own != shape {
            return Err(wrong(format!("`{name}` is {own:?}, not {shape:?}")));
        }
        Ok(values.clone())
    }
}
