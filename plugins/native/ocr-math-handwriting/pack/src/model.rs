//! Reading models in the shared inference process of the application.
//!
//! | Model | Input | Answer |
//! | --- | --- | --- |
//! | `handwriting-recognition` | `x` F32 `[1, 3, 48, 320, 640, 960 or 1280]` | F32 `[1, steps, 2]`, the best symbol of every step and its probability. 0 is the blank |
//! | `handwriting-vocabulary` | nothing | U8, one symbol per line without the blank |
//! | `formula-encoder` | `pixel_values` F32 `[1, 3, 384, 384]` | F32 `[1, places, size]` |
//! | `formula-decoder` | `input_ids` I64 `[1, n]`, `encoder_hidden_states` | F32 `[1, n, symbols]`, logits |
//! | `formula-vocabulary` | nothing | U8, one token per line. `</s>` starts and ends a formula |

use lattice_pack_sdk::{
    Bytes, Content, Host, InferenceRequest, PackError, PackResult, Tensor, TensorElement,
};

use crate::picture::{Area, Picture};

pub const HEIGHT: usize = 48;
pub const WIDTHS: [usize; 4] = [320, 640, 960, 1_280];
const FORMULA_SIDE: usize = 384;
const LONGEST: usize = 256;
/// Margins in which a formula is shown to the model, which reads all of them together. Its slips
/// differ from one to the other, so the mean of its answers is right more often than any of them.
const MARGINS: [usize; 3] = [5, 10, 18];

fn odd(model: &str) -> PackError {
    PackError::internal(format!("the model `{model}` answered in an unknown way"))
}

fn tensor(name: &str, element: TensorElement, shape: &[usize], bytes: Vec<u8>) -> Tensor {
    Tensor {
        name: name.into(),
        element,
        shape: shape.iter().map(|side| *side as u64).collect(),
        data: Content::Inline(Bytes(bytes)),
    }
}

fn ask(host: &dyn Host, model: &str, inputs: Vec<Tensor>) -> PackResult<Tensor> {
    let answer = host.infer(&InferenceRequest {
        model: model.into(),
        inputs,
    })?;
    answer.into_iter().next().ok_or_else(|| odd(model))
}

/// Finite values of an answer `[1, rows, columns]`.
fn table(model: &str, tensor: &Tensor) -> PackResult<(Vec<f32>, usize, usize)> {
    let (Content::Inline(Bytes(bytes)), &[1, rows, columns], TensorElement::F32) =
        (&tensor.data, &tensor.shape[..], tensor.element)
    else {
        return Err(odd(model));
    };
    let (values, rest) = bytes.as_chunks::<4>();
    let values: Vec<f32> = values
        .iter()
        .map(|value| f32::from_le_bytes(*value))
        .collect();
    let fits = rows.checked_mul(columns) == Some(values.len() as u64);
    if !fits
        || values.is_empty()
        || !rest.is_empty()
        || !values.iter().all(|value| value.is_finite())
    {
        return Err(odd(model));
    }
    Ok((values, rows as usize, columns as usize))
}

fn vocabulary(host: &dyn Host, model: &str) -> PackResult<Vec<String>> {
    let answer = ask(host, model, Vec::new())?;
    let Content::Inline(Bytes(bytes)) = answer.data else {
        return Err(odd(model));
    };
    let text = String::from_utf8(bytes).map_err(|_| odd(model))?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    Ok(text.split('\n').map(str::to_owned).collect())
}

fn largest(row: &[f32]) -> (usize, f32) {
    let start = (0, f32::NEG_INFINITY);
    row.iter().copied().enumerate().fold(
        start,
        |best, next| if next.1 > best.1 { next } else { best },
    )
}

/// What a model read, and how sure it was from 0 to 1. For a formula this is the chance that all
/// of it is right, because one wrong sign makes another formula.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub text: String,
    pub confidence: f32,
    /// The model did not come to an end.
    pub unfinished: bool,
}

/// Reads lines of writing.
pub struct Writing(Vec<String>);

impl Writing {
    pub fn load(host: &dyn Host) -> PackResult<Self> {
        vocabulary(host, "handwriting-vocabulary").map(Self)
    }

    pub fn read(&self, host: &dyn Host, picture: &Picture, line: Area) -> PackResult<Reading> {
        let most = WIDTHS[3] * line.down.len() / HEIGHT;
        let (mut text, mut sure, mut count) = (String::new(), 0.0, 0);
        for part in picture.split(line, most.max(1)) {
            let width = (part.across.len() * HEIGHT)
                .div_ceil(part.down.len())
                .clamp(1, WIDTHS[3]);
            let bucket = WIDTHS
                .into_iter()
                .find(|bucket| width <= *bucket)
                .unwrap_or(WIDTHS[3]);
            let bytes = picture.scaled(&part, width, HEIGHT).channels(bucket);
            let input = tensor("x", TensorElement::F32, &[1, 3, HEIGHT, bucket], bytes);
            let model = "handwriting-recognition";
            let (values, _, columns) = table(model, &ask(host, model, vec![input])?)?;
            if columns != 2 {
                return Err(odd(model));
            }
            let mut before = 0;
            for row in values.chunks(columns) {
                let (symbol, probability) = (row[0] as usize, row[1]);
                if symbol != 0 && symbol != before {
                    text.push_str(self.0.get(symbol - 1).ok_or_else(|| odd(model))?);
                    sure += probability.clamp(0.0, 1.0);
                    count += 1;
                }
                before = symbol;
            }
        }
        let confidence = if count == 0 { 0.0 } else { sure / count as f32 };
        Ok(Reading {
            text: text.trim().into(),
            confidence,
            unfinished: false,
        })
    }
}

/// Reads formulas.
pub struct Formulas {
    tokens: Vec<String>,
    end: usize,
}

impl Formulas {
    pub fn load(host: &dyn Host) -> PackResult<Self> {
        let tokens = vocabulary(host, "formula-vocabulary")?;
        let end = tokens.iter().position(|token| token == "</s>");
        Ok(Self {
            end: end.ok_or_else(|| odd("formula-vocabulary"))?,
            tokens,
        })
    }

    pub fn read(
        &self,
        host: &dyn Host,
        picture: &Picture,
        mut each: impl FnMut() -> PackResult<()>,
    ) -> PackResult<Reading> {
        let mut views = Vec::with_capacity(MARGINS.len());
        for margin in MARGINS {
            each()?;
            let framed = picture.framed(margin);
            let bytes = framed
                .scaled(&framed.whole(), FORMULA_SIDE, FORMULA_SIDE)
                .channels(FORMULA_SIDE);
            let shape = [1, 3, FORMULA_SIDE, FORMULA_SIDE];
            let input = tensor("pixel_values", TensorElement::F32, &shape, bytes);
            let mut hidden = ask(host, "formula-encoder", vec![input])?;
            table("formula-encoder", &hidden)?;
            hidden.name = "encoder_hidden_states".into();
            views.push(hidden);
        }
        let model = "formula-decoder";
        let mut ids = vec![self.end];
        let (mut sure, mut unfinished) = (0.0, true);
        while ids.len() < LONGEST {
            let bytes = ids
                .iter()
                .flat_map(|id| (*id as i64).to_le_bytes())
                .collect();
            let input = tensor("input_ids", TensorElement::I64, &[1, ids.len()], bytes);
            let mut mean = vec![0.0; self.tokens.len()];
            for hidden in &views {
                each()?;
                let answer = ask(host, model, vec![input.clone(), hidden.clone()])?;
                let (values, rows, columns) = table(model, &answer)?;
                if columns != self.tokens.len() || rows != ids.len() {
                    return Err(odd(model));
                }
                let last = &values[(rows - 1) * columns..];
                let (_, top) = largest(last);
                let all = last.iter().map(|value| (value - top).exp()).sum::<f32>();
                for (mean, value) in mean.iter_mut().zip(last) {
                    *mean += (value - top - all.ln()) / MARGINS.len() as f32;
                }
            }
            let (token, chance) = largest(&mean);
            sure += chance;
            if token == self.end {
                unfinished = false;
                break;
            }
            ids.push(token);
        }
        let special =
            |token: &&String| !(token.starts_with('<') && token.ends_with('>') && token.len() > 2);
        let text: String = ids[1..]
            .iter()
            .map(|id| &self.tokens[*id])
            .filter(special)
            .map(String::as_str)
            .collect();
        Ok(Reading {
            text: text.trim().into(),
            confidence: sure.exp(),
            unfinished,
        })
    }
}
