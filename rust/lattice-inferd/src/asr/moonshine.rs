use lattice_harness_api::{HarnessError, HarnessResult};
use ort::session::{Session, SessionInputValue};
use ort::value::{DynValue, Tensor};

use super::vocabulary::Vocabulary;
use super::{bucket, Recognizer, BUCKET_SECONDS};
use crate::audio::SPEECH_RATE;
use crate::models::InstalledModel;
use crate::runtime::{engine_error, open_shared};

pub const ENCODER_FILE: &str = "encoder.ort";
pub const DECODER_FILE: &str = "decoder.ort";
pub const VOCABULARY_FILE: &str = "tokenizer.bin";

const START: i64 = 1;
const END: usize = 2;
/// Nobody says more tokens than this in a second. Without the limit a model that loops on one
/// word would never end.
const TOKENS_PER_SECOND: f32 = 6.5;
const PAST: &str = "past_key_values.";

/// A Moonshine model: an encoder, and a decoder that answers one token at a time.
pub struct Moonshine {
    encoder: Session,
    decoder: Session,
    vocabulary: Vocabulary,
    /// The names of the decoder's memory inputs, with its heads and their width.
    memory: Vec<String>,
    heads: usize,
    width: usize,
}

impl Moonshine {
    pub fn open(model: &InstalledModel) -> HarnessResult<Self> {
        let encoder = open_shared(&model.read(ENCODER_FILE)?)?;
        let decoder = open_shared(&model.read(DECODER_FILE)?)?;
        let vocabulary = Vocabulary::read(&model.read(VOCABULARY_FILE)?)?;
        let memory: Vec<String> = decoder
            .inputs()
            .iter()
            .map(|input| input.name().to_owned())
            .filter(|name| name.starts_with(PAST))
            .collect();
        let shape = decoder
            .inputs()
            .iter()
            .find(|input| input.name().starts_with(PAST))
            .and_then(|input| input.dtype().tensor_shape().map(|shape| shape.to_vec()));
        let Some([_, heads, _, width]) = shape.as_deref() else {
            return Err(engine_error("this is not a Moonshine decoder"));
        };
        let size = |value: i64| {
            usize::try_from(value)
                .ok()
                .filter(|value| *value > 0)
                .ok_or_else(|| engine_error("the decoder has no fixed memory size"))
        };
        Ok(Self {
            heads: size(*heads)?,
            width: size(*width)?,
            encoder,
            decoder,
            vocabulary,
            memory,
        })
    }

    fn encode(&mut self, speech: &[f32]) -> HarnessResult<DynValue> {
        let size = bucket(speech.len())
            .ok_or_else(|| HarnessError::invalid("this speech is too long for one pass"))?;
        let mut padded = Vec::with_capacity(size);
        padded.extend_from_slice(speech);
        padded.resize(size, 0.0);
        let input = Tensor::from_array(([1, size], padded)).map_err(engine_error)?;
        let mask = mask(speech.len()).map_err(engine_error)?;
        let mut outputs = self
            .encoder
            .run(ort::inputs!["input_values" => input, "attention_mask" => mask])
            .map_err(engine_error)?;
        outputs
            .remove("last_hidden_state")
            .ok_or_else(|| engine_error("the encoder gave no answer"))
    }

    fn decode(&mut self, hidden: &DynValue, speech: usize) -> ort::Result<Vec<usize>> {
        let mask = mask(speech)?;
        let seconds = speech as f32 / SPEECH_RATE as f32;
        let limit = (seconds * TOKENS_PER_SECOND).ceil() as usize + 1;
        let mut memory: Vec<(String, DynValue)> = Vec::with_capacity(self.memory.len());
        for name in &self.memory {
            let shape = [1, self.heads, 1, self.width];
            let empty = Tensor::from_array((shape, vec![0.0_f32; self.heads * self.width]))?;
            memory.push((name.clone(), empty.into_dyn()));
        }
        let mut tokens: Vec<usize> = Vec::new();
        for step in 0..limit {
            let last = match tokens.last() {
                Some(token) => *token as i64,
                None => START,
            };
            let ids = Tensor::from_array(([1_usize, 1], vec![last]))?;
            let again = Tensor::from_array(([1_usize], vec![step > 0]))?;
            let mut inputs: Vec<(&str, SessionInputValue<'_>)> = vec![
                ("input_ids", ids.into()),
                ("use_cache_branch", again.into()),
                ("encoder_hidden_states", hidden.into()),
                ("encoder_attention_mask", (&mask).into()),
            ];
            inputs.extend(
                memory
                    .iter()
                    .map(|(name, value)| (name.as_str(), value.into())),
            );
            let mut outputs = self.decoder.run(inputs)?;
            let token = outputs
                .get("logits")
                .map(|logits| logits.try_extract_tensor::<f32>().map(|(_, all)| best(all)))
                .transpose()?
                .flatten();
            let Some(token) = token.filter(|token| *token != END) else {
                break;
            };
            tokens.push(token);
            for (name, value) in &mut memory {
                if step > 0 && name.contains(".encoder.") {
                    continue;
                }
                let present = name.replacen(PAST, "present.", 1);
                if let Some(next) = outputs.remove(&present) {
                    *value = next;
                }
            }
        }
        Ok(tokens)
    }
}

/// Tells sound from padding, for the bucket of `speech` samples.
fn mask(speech: usize) -> ort::Result<Tensor<i64>> {
    let size = bucket(speech).unwrap_or(speech);
    let mask: Vec<i64> = (0..size).map(|at| i64::from(at < speech)).collect();
    Tensor::from_array(([1, size], mask))
}

fn best(logits: &[f32]) -> Option<usize> {
    logits
        .iter()
        .enumerate()
        .max_by(|left, right| left.1.total_cmp(right.1))
        .map(|(index, _)| index)
}

impl Recognizer for Moonshine {
    fn longest(&self) -> usize {
        BUCKET_SECONDS.iter().max().copied().unwrap_or(1) * SPEECH_RATE as usize
    }

    fn transcribe(&mut self, speech: &[f32]) -> HarnessResult<String> {
        if speech.is_empty() {
            return Ok(String::new());
        }
        let hidden = self.encode(speech)?;
        let tokens = self.decode(&hidden, speech.len()).map_err(engine_error)?;
        Ok(self.vocabulary.text(&tokens))
    }
}
