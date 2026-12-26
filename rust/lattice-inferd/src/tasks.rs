//! Work that packs ask for by its name, such as `speaker-embedding`, and the installed models that
//! do it. A pack never sees a file, a model or another pack's data.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lattice_harness_api::{HarnessError, HarnessResult};
use ort::session::{Session, SessionInputValue};
use ort::value::{DynValue, Tensor, TensorElementType};
use serde::{Deserialize, Serialize};

use crate::models::{InstalledModel, SILERO_MODEL, VAD_FILE};
use crate::runtime::{engine_error, open_shared};
use crate::vad::{SileroDetector, SpeechDetector, SILERO_WINDOW};

/// Numbers in one tensor, 4 MiB of them.
const MOST_NUMBERS: usize = 1 << 20;
/// Moments that one call may walk through.
const MOST_STEPS: usize = 4_096;

/// How a file answers for its task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The network as it is.
    Network,
    /// A network that takes one moment of this axis and carries the rest of its inputs along.
    Moments { axis: usize },
    /// How likely it is that somebody speaks in each window, `[windows, 512]` to `[windows]`.
    Speech,
    /// The best symbol of every step and its probability, `[1, steps, 2]`.
    Best,
    /// The token that follows all given ones and its probability, `[1, 1, 2]`.
    Next,
    /// The symbols of a PaddleOCR description, one per line.
    PaddleSymbols,
    /// The tokens of a `tokenizer.json`, one per line.
    Tokens,
}

/// One name that packs may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Task {
    pub name: &'static str,
    /// The known model that has to be installed.
    pub model: &'static str,
    pub file: &'static str,
    pub form: Form,
}

pub const EMBEDDING_FILE: &str = "embedding.onnx";
pub const ENHANCER_FILE: &str = "enhancer.onnx";
pub const READER_FILE: &str = "reader.onnx";
pub const SYMBOLS_FILE: &str = "symbols.yml";
pub const FORMULA_ENCODER_FILE: &str = "encoder.onnx";
pub const FORMULA_DECODER_FILE: &str = "decoder.onnx";
pub const TOKENS_FILE: &str = "tokenizer.json";

pub const SPEAKER_MODEL: &str = "wespeaker-resnet34";
pub const ENHANCER_MODEL: &str = "gtcrn-16k";
pub const READER_MODEL: &str = "pp-ocrv5-korean";
pub const FORMULA_MODEL: &str = "texteller-3";

pub const TASKS: &[Task] = &[
    Task {
        name: "speaker-embedding",
        model: SPEAKER_MODEL,
        file: EMBEDDING_FILE,
        form: Form::Network,
    },
    Task {
        name: "speech-activity",
        model: SILERO_MODEL,
        file: VAD_FILE,
        form: Form::Speech,
    },
    Task {
        name: "speech-enhancement",
        model: ENHANCER_MODEL,
        file: ENHANCER_FILE,
        form: Form::Moments { axis: 2 },
    },
    Task {
        name: "handwriting-recognition",
        model: READER_MODEL,
        file: READER_FILE,
        form: Form::Best,
    },
    Task {
        name: "handwriting-vocabulary",
        model: READER_MODEL,
        file: SYMBOLS_FILE,
        form: Form::PaddleSymbols,
    },
    Task {
        name: "formula-encoder",
        model: FORMULA_MODEL,
        file: FORMULA_ENCODER_FILE,
        form: Form::Network,
    },
    Task {
        name: "formula-decoder",
        model: FORMULA_MODEL,
        file: FORMULA_DECODER_FILE,
        form: Form::Next,
    },
    Task {
        name: "formula-vocabulary",
        model: FORMULA_MODEL,
        file: TOKENS_FILE,
        form: Form::Tokens,
    },
];

pub fn task(name: &str) -> Option<&'static Task> {
    TASKS.iter().find(|task| task.name == name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Element {
    F32,
    I64,
    U8,
}

/// A tensor as it goes through the pipe, its little-endian values in base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub name: String,
    pub element: Element,
    pub shape: Vec<u64>,
    pub data: String,
}

/// Asks for one task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    /// Keeps the loaded models of different owners apart.
    pub domain: String,
    pub task: String,
    pub inputs: Vec<Block>,
}

fn wrong(text: impl Into<String>) -> HarnessError {
    HarnessError::invalid(text)
}

impl Block {
    fn new(name: &str, element: Element, shape: &[usize], bytes: &[u8]) -> Self {
        Self {
            name: name.into(),
            element,
            shape: shape.iter().map(|side| *side as u64).collect(),
            data: STANDARD.encode(bytes),
        }
    }

    fn numbers(name: &str, shape: &[usize], values: &[f32]) -> Self {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        Self::new(name, Element::F32, shape, &bytes)
    }

    /// The sides and the bytes, once they fit together.
    fn open(&self) -> HarnessResult<(Vec<usize>, Vec<u8>)> {
        let sides: Option<Vec<usize>> = self
            .shape
            .iter()
            .map(|side| usize::try_from(*side).ok().filter(|side| *side > 0))
            .collect();
        let sides = sides.ok_or_else(|| wrong("a tensor has an empty side"))?;
        let count = sides
            .iter()
            .try_fold(1_usize, |all, side| all.checked_mul(*side));
        let count = count
            .filter(|count| *count <= MOST_NUMBERS)
            .ok_or_else(|| wrong("a tensor is too large"))?;
        let bytes = STANDARD
            .decode(&self.data)
            .map_err(|error| wrong(format!("a tensor is not base64: {error}")))?;
        let wide = match self.element {
            Element::F32 => 4,
            Element::I64 => 8,
            Element::U8 => 1,
        };
        if bytes.len() != count * wide {
            return Err(wrong("a tensor does not hold what its shape says"));
        }
        Ok((sides, bytes))
    }

    fn floats(&self) -> HarnessResult<(Vec<usize>, Vec<f32>)> {
        if self.element != Element::F32 {
            return Err(wrong(format!("{} has to hold F32 values", self.name)));
        }
        let (sides, bytes) = self.open()?;
        let values = bytes.as_chunks::<4>().0.iter();
        Ok((
            sides,
            values.map(|four| f32::from_le_bytes(*four)).collect(),
        ))
    }

    fn value(&self) -> HarnessResult<DynValue> {
        match self.element {
            Element::F32 => {
                let (sides, values) = self.floats()?;
                let tensor = Tensor::from_array((sides, values)).map_err(engine_error)?;
                Ok(tensor.into_dyn())
            }
            Element::I64 => {
                let (sides, bytes) = self.open()?;
                let values = bytes.as_chunks::<8>().0.iter();
                let values: Vec<i64> = values.map(|eight| i64::from_le_bytes(*eight)).collect();
                let tensor = Tensor::from_array((sides, values)).map_err(engine_error)?;
                Ok(tensor.into_dyn())
            }
            Element::U8 => Err(wrong("a network takes no U8 tensor")),
        }
    }
}

enum Ready {
    Session { session: Session, form: Form },
    Speech(SileroDetector),
    Text(String),
}

/// A task whose model is loaded.
pub struct Loaded(Ready);

/// Symbols of a PaddleOCR description. The last one is the space that its decoder adds.
fn paddle_symbols(text: &str) -> HarnessResult<String> {
    let mut lines = text
        .lines()
        .skip_while(|line| line.trim() != "character_dict:");
    lines.next();
    let mut symbols = String::new();
    for line in lines {
        let Some(entry) = line.trim_start().strip_prefix("- ") else {
            break;
        };
        let bare = |mark: char| {
            let inner = entry.strip_prefix(mark)?.strip_suffix(mark)?;
            (!inner.is_empty()).then_some(inner)
        };
        match (bare('\''), bare('"')) {
            (Some("''"), _) => symbols.push('\''),
            (Some(inner), _) => symbols.push_str(inner),
            (_, Some(inner)) => symbols.push_str(inner.strip_prefix('\\').unwrap_or(inner)),
            _ => symbols.push_str(entry),
        }
        symbols.push('\n');
    }
    if symbols.is_empty() {
        return Err(wrong("the description of the model names no symbols"));
    }
    symbols.push(' ');
    Ok(symbols)
}

/// Tokens of a byte-level `tokenizer.json` in the order of their numbers.
fn tokens(text: &str) -> HarnessResult<String> {
    #[derive(Deserialize)]
    struct Words {
        vocab: std::collections::HashMap<String, usize>,
    }
    #[derive(Deserialize)]
    struct Added {
        id: usize,
        content: String,
    }
    #[derive(Deserialize)]
    struct File {
        model: Words,
        #[serde(default)]
        added_tokens: Vec<Added>,
    }
    let file: File = serde_json::from_str(text)
        .map_err(|error| wrong(format!("the tokens of the model: {error}")))?;
    let vocab = file.model.vocab;
    let added = file.added_tokens.into_iter();
    let extra: Vec<(String, usize)> = added
        .filter(|token| !vocab.contains_key(&token.content))
        .map(|token| (token.content, token.id))
        .collect();
    let mut all = vec![None; vocab.len() + extra.len()];
    for (word, place) in vocab.into_iter().chain(extra) {
        // WHY: byte-level tokenizers write a space as `Ġ` and a line break as `Ċ`.
        let word = word.replace(['\u{120}', '\u{10a}'], " ");
        *all.get_mut(place)
            .ok_or_else(|| wrong("the tokens of the model have gaps"))? = Some(word);
    }
    let all: Option<Vec<String>> = all.into_iter().collect();
    all.map(|all| all.join("\n"))
        .ok_or_else(|| wrong("the tokens of the model have gaps"))
}

impl Loaded {
    pub fn open(model: &InstalledModel, task: &Task) -> HarnessResult<Self> {
        let bytes = model.read(task.file)?;
        let text = |bytes: Vec<u8>| {
            String::from_utf8(bytes).map_err(|_| wrong("the symbols of the model are not text"))
        };
        Ok(Self(match task.form {
            Form::PaddleSymbols => Ready::Text(paddle_symbols(&text(bytes)?)?),
            Form::Tokens => Ready::Text(tokens(&text(bytes)?)?),
            Form::Speech => Ready::Speech(SileroDetector::open(&bytes)?),
            form => Ready::Session {
                session: open_shared(&bytes)?,
                form,
            },
        }))
    }

    pub fn run(&mut self, inputs: &[Block]) -> HarnessResult<Vec<Block>> {
        match &mut self.0 {
            Ready::Text(text) => {
                let bytes = text.as_bytes();
                Ok(vec![Block::new(
                    "symbols",
                    Element::U8,
                    &[bytes.len()],
                    bytes,
                )])
            }
            Ready::Speech(detector) => speech(detector, inputs),
            Ready::Session { session, form } => {
                let wanted: Vec<&str> = session.inputs().iter().map(|input| input.name()).collect();
                let given: Vec<&str> = inputs.iter().map(|input| input.name.as_str()).collect();
                let known = given.iter().all(|name| wanted.contains(name));
                match *form {
                    _ if !known => Err(wrong(format!("the model takes {}", wanted.join(", ")))),
                    Form::Moments { axis } => moments(session, inputs, axis),
                    Form::Next => next(session, inputs),
                    form => whole(session, inputs, form == Form::Best),
                }
            }
        }
    }
}

fn whole(session: &mut Session, inputs: &[Block], best: bool) -> HarnessResult<Vec<Block>> {
    let mut values: Vec<(String, SessionInputValue<'_>)> = Vec::with_capacity(inputs.len());
    for input in inputs {
        values.push((input.name.clone(), input.value()?.into()));
    }
    let name = session
        .outputs()
        .first()
        .map(|output| output.name().to_owned())
        .ok_or_else(|| wrong("the model answers nothing"))?;
    let outputs = session.run(values).map_err(engine_error)?;
    let (shape, numbers) = outputs[name.as_str()]
        .try_extract_tensor::<f32>()
        .map_err(engine_error)?;
    let sides: Vec<usize> = shape.iter().map(|side| *side as usize).collect();
    if !best {
        return Ok(vec![Block::numbers(&name, &sides, numbers)]);
    }
    let &[1, steps, symbols] = &sides[..] else {
        return Err(wrong("the model does not answer with steps and symbols"));
    };
    let top =
        |row: &[f32]| {
            let start = (0, f32::NEG_INFINITY);
            let (place, value) = row.iter().copied().enumerate().fold(start, |top, next| {
                if next.1 > top.1 {
                    next
                } else {
                    top
                }
            });
            [place as f32, value]
        };
    let found: Vec<f32> = numbers.chunks_exact(symbols.max(1)).flat_map(top).collect();
    Ok(vec![Block::numbers(&name, &[1, steps, 2], &found)])
}

/// Reads all given tokens at once. The memory for single steps that some files take stays empty.
fn next(session: &mut Session, inputs: &[Block]) -> HarnessResult<Vec<Block>> {
    let mut values: Vec<(String, SessionInputValue<'_>)> = Vec::new();
    for place in session.inputs() {
        let name = place.name();
        let value = match inputs.iter().find(|input| input.name == name) {
            Some(input) => input.value()?,
            None if place.dtype().tensor_type() == Some(TensorElementType::Bool) => {
                let no = Tensor::from_array(([1], vec![false])).map_err(engine_error)?;
                no.into_dyn()
            }
            None => {
                let shape = place.dtype().tensor_shape();
                let shape = shape.ok_or_else(|| wrong(format!("the model needs {name}")))?;
                let sides: Vec<i64> = shape
                    .iter()
                    .enumerate()
                    .map(|(at, side)| if *side < 0 { i64::from(at == 0) } else { *side })
                    .collect();
                if sides.iter().all(|side| *side > 0) {
                    return Err(wrong(format!("the model needs {name}")));
                }
                let empty = Tensor::<f32>::new(session.allocator(), sides).map_err(engine_error)?;
                empty.into_dyn()
            }
        };
        values.push((name.to_owned(), value.into()));
    }
    let name = session
        .outputs()
        .first()
        .map(|output| output.name().to_owned())
        .ok_or_else(|| wrong("the model answers nothing"))?;
    let outputs = session.run(values).map_err(engine_error)?;
    let (shape, numbers) = outputs[name.as_str()]
        .try_extract_tensor::<f32>()
        .map_err(engine_error)?;
    let &[1, _, symbols] = &shape[..] else {
        return Err(wrong("the model does not answer with steps and symbols"));
    };
    let last = &numbers[numbers.len().saturating_sub(symbols.max(1) as usize)..];
    Ok(vec![Block::numbers(&name, &[1, 1, 2], &likeliest(last))])
}

/// The place of the largest value and its share after softmax.
fn likeliest(values: &[f32]) -> [f32; 2] {
    let start = (0, f32::NEG_INFINITY);
    let (place, top) =
        values.iter().copied().enumerate().fold(
            start,
            |top, next| {
                if next.1 > top.1 {
                    next
                } else {
                    top
                }
            },
        );
    let all: f32 = values.iter().map(|value| (value - top).exp()).sum();
    [place as f32, 1.0 / all]
}

/// Listens to windows that follow each other. Every call starts with an empty memory.
fn speech(detector: &mut dyn SpeechDetector, inputs: &[Block]) -> HarnessResult<Vec<Block>> {
    let [input] = inputs else {
        return Err(wrong("the model takes one tensor"));
    };
    let (sides, values) = input.floats()?;
    let &[windows, SILERO_WINDOW] = &sides[..] else {
        return Err(wrong(format!("a window has {SILERO_WINDOW} samples")));
    };
    detector.reset();
    let found: HarnessResult<Vec<f32>> = values
        .as_chunks::<SILERO_WINDOW>()
        .0
        .iter()
        .map(|window| detector.probability(window))
        .collect();
    Ok(vec![Block::numbers("speech", &[windows], &found?)])
}

/// Walks along one axis. What the network remembers starts at zero in every call.
fn moments(session: &mut Session, inputs: &[Block], axis: usize) -> HarnessResult<Vec<Block>> {
    let [input] = inputs else {
        return Err(wrong("the model takes one tensor"));
    };
    let (sides, values) = input.floats()?;
    let steps = *sides
        .get(axis)
        .filter(|steps| **steps <= MOST_STEPS)
        .ok_or_else(|| wrong("the tensor has too few sides or too many moments"))?;
    let outer: usize = sides[..axis].iter().product();
    let inner: usize = sides[axis + 1..].iter().product();
    let mut one = sides.clone();
    one[axis] = 1;
    let mut kept = Vec::new();
    for place in session
        .inputs()
        .iter()
        .filter(|each| each.name() != input.name)
    {
        let shape = place.dtype().tensor_shape();
        let sides: Option<Vec<usize>> = shape.and_then(|shape| {
            let sides = shape.iter().map(|side| usize::try_from(*side).ok());
            sides.collect()
        });
        let sides = sides.ok_or_else(|| wrong("the memory of the model has no fixed size"))?;
        let empty = vec![0.0_f32; sides.iter().product()];
        let empty = Tensor::from_array((sides, empty)).map_err(engine_error)?;
        kept.push((place.name().to_owned(), empty.into_dyn()));
    }
    let name = session
        .outputs()
        .first()
        .map(|output| output.name().to_owned())
        .ok_or_else(|| wrong("the model answers nothing"))?;
    let mut answer = vec![0.0_f32; values.len()];
    for step in 0..steps {
        let mut moment = Vec::with_capacity(outer * inner);
        for row in 0..outer {
            let start = (row * steps + step) * inner;
            moment.extend_from_slice(&values[start..start + inner]);
        }
        let moment = Tensor::from_array((one.clone(), moment)).map_err(engine_error)?;
        let mut given: Vec<(String, SessionInputValue<'_>)> =
            vec![(input.name.clone(), moment.into_dyn().into())];
        given.extend(kept.drain(..).map(|(name, value)| (name, value.into())));
        let names: Vec<String> = given[1..].iter().map(|(name, _)| name.clone()).collect();
        let mut outputs = session.run(given).map_err(engine_error)?;
        for name in names {
            let next = outputs.remove(format!("{name}_out"));
            let next = next.ok_or_else(|| wrong("the model does not give its memory back"))?;
            kept.push((name, next));
        }
        let (_, found) = outputs[name.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(engine_error)?;
        if found.len() != outer * inner {
            return Err(wrong("the model answered in another size"));
        }
        for (row, part) in found.chunks_exact(inner).enumerate() {
            let start = (row * steps + step) * inner;
            answer[start..start + inner].copy_from_slice(part);
        }
    }
    Ok(vec![Block::numbers(&name, &sides, &answer)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{known, SpeechModelKind};

    #[test]
    fn every_task_belongs_to_a_known_file() {
        for (place, task) in TASKS.iter().enumerate() {
            let model = known(task.model).expect("model");
            let kind = match task.form {
                Form::Speech => SpeechModelKind::VoiceActivity,
                _ => SpeechModelKind::Pack,
            };
            assert_eq!(model.kind, kind);
            assert!(model.pins.iter().any(|pin| pin.path == task.file));
            assert!(TASKS[..place].iter().all(|other| other.name != task.name));
        }
        assert!(task("anything").is_none());
    }

    #[test]
    fn windows_are_heard_in_their_order_with_an_empty_memory() {
        struct Counting(f32);
        impl SpeechDetector for Counting {
            fn window(&self) -> usize {
                SILERO_WINDOW
            }
            fn probability(&mut self, window: &[f32]) -> HarnessResult<f32> {
                self.0 += 1.0;
                Ok(self.0 + window[0])
            }
            fn reset(&mut self) {
                self.0 = 0.0;
            }
        }
        let mut detector = Counting(7.0);
        let sound: Vec<f32> = (0..3).flat_map(|at| [at as f32 / 10.0; 512]).collect();
        let block = Block::numbers("sound", &[3, 512], &sound);
        for _ in 0..2 {
            let answer = speech(&mut detector, std::slice::from_ref(&block)).expect("answer");
            let (sides, values) = answer[0].floats().expect("numbers");
            assert_eq!((sides, values), (vec![3], vec![1.0, 2.1, 3.2]));
        }
        let long = MOST_NUMBERS / SILERO_WINDOW + 1;
        let long = Block::numbers(
            "sound",
            &[long, SILERO_WINDOW],
            &vec![0.0; long * SILERO_WINDOW],
        );
        for bad in [Block::numbers("sound", &[2, 256], &[0.0; 512]), long] {
            assert!(speech(&mut detector, &[bad]).is_err());
        }
        assert!(speech(&mut detector, &[]).is_err());
    }

    #[test]
    fn symbols_are_read_in_their_order() {
        let text = "Global:\n  a: 1\nPostProcess:\n  name: CTCLabelDecode\n  character_dict:\n  - 가\n  - ''''\n  - '-'\n  - \"\\\\\"\n  - \u{3000}\nEnd:\n  - no\n";
        assert_eq!(
            paddle_symbols(text).expect("symbols"),
            "가\n'\n-\n\\\n\u{3000}\n "
        );
        assert!(paddle_symbols("Global:\n").is_err());
        let text = r#"{"model": {"vocab": {"</s>": 0, "\\frac": 2, "Ġx": 1}}}"#;
        assert_eq!(tokens(text).expect("tokens"), "</s>\n x\n\\frac");
        assert!(tokens(r#"{"model": {"vocab": {"a": 0, "b": 4}}}"#).is_err());
        let text = r#"{"model": {"vocab": {"</s>": 0, "x": 1}},
            "added_tokens": [{"id": 0, "content": "</s>"}, {"id": 2, "content": "가"}]}"#;
        assert_eq!(tokens(text).expect("tokens"), "</s>\nx\n가");
    }

    #[test]
    fn the_likeliest_token_comes_with_its_share() {
        let [place, share] = likeliest(&[1.0, 3.0, 3.0 - f32::ln(3.0)]);
        assert_eq!(place, 1.0);
        assert!((share - 1.0 / (1.0 + 1.0 / 3.0 + (-2.0_f32).exp())).abs() < 1e-6);
    }

    #[test]
    fn a_tensor_has_to_hold_what_it_says() {
        let good = Block::numbers("x", &[1, 2], &[1.0, 2.0]);
        assert_eq!(good.floats().expect("floats"), (vec![1, 2], vec![1.0, 2.0]));
        for shape in [vec![1, 3], vec![0, 2], vec![u64::MAX, 2], vec![1 << 40]] {
            let bad = Block {
                shape,
                ..good.clone()
            };
            assert!(bad.open().is_err());
        }
        let odd = Block {
            element: Element::U8,
            ..good
        };
        assert!(odd.value().is_err());
    }
}
