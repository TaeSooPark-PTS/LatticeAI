//! Speech enhancement with a model in the shared inference process.

use lattice_pack_sdk::{
    Bytes, Content, Host, InferenceRequest, PackError, PackResult, Tensor, TensorElement,
};
use rustfft::num_complex::Complex;

/// Name of the model in the inference process. It takes `mix` with the shape
/// `[1, 257, frames, 2]`, the real and imaginary parts of 32 ms pieces at 16 kHz, and gives the same
/// for the clean speech.
pub const MODEL: &str = "speech-enhancement";
pub const RATE: u32 = 16_000;
pub const SIZE: usize = 512;
const BINS: usize = SIZE / 2 + 1;
/// Frames in one call, and the ones at its start that only prepare the model.
const FRAMES: usize = 600;
const LEAD: usize = 60;

fn call(host: &dyn Host, frames: &[Vec<Complex<f32>>]) -> PackResult<Vec<Vec<Complex<f32>>>> {
    let mut bytes = Vec::with_capacity(frames.len() * BINS * 8);
    for bin in 0..BINS {
        for frame in frames {
            bytes.extend_from_slice(&frame[bin].re.to_le_bytes());
            bytes.extend_from_slice(&frame[bin].im.to_le_bytes());
        }
    }
    let shape = vec![1, BINS as u64, frames.len() as u64, 2];
    let answer = host.infer(&InferenceRequest {
        model: MODEL.into(),
        inputs: vec![Tensor {
            name: "mix".into(),
            element: TensorElement::F32,
            shape: shape.clone(),
            data: Content::Inline(Bytes(bytes)),
        }],
    })?;
    let odd = || PackError::internal("the speech model answered in an unknown way");
    let tensor = answer
        .first()
        .filter(|tensor| tensor.element == TensorElement::F32 && tensor.shape == shape);
    let Some(Content::Inline(Bytes(bytes))) = tensor.map(|tensor| &tensor.data) else {
        return Err(odd());
    };
    let values: Vec<f32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect();
    if values.len() != frames.len() * BINS * 2 || !values.iter().all(|value| value.is_finite()) {
        return Err(odd());
    }
    let place = |frame: usize, bin: usize| (bin * frames.len() + frame) * 2;
    let value = |at: usize| Complex::new(values[at], values[at + 1]);
    let frame = |frame: usize| (0..BINS).map(|bin| value(place(frame, bin))).collect();
    Ok((0..frames.len()).map(frame).collect())
}

/// Clean speech for all frames. The model keeps nothing between two calls.
pub fn enhance(
    host: &dyn Host,
    frames: &[Vec<Complex<f32>>],
    mut each: impl FnMut(usize) -> PackResult<()>,
) -> PackResult<Vec<Vec<Complex<f32>>>> {
    let mut out: Vec<Vec<Complex<f32>>> = Vec::with_capacity(frames.len());
    while out.len() < frames.len() {
        each(out.len())?;
        let start = out.len().saturating_sub(LEAD);
        let end = (start + FRAMES).min(frames.len());
        let known = out.len() - start;
        out.extend(call(host, &frames[start..end])?.into_iter().skip(known));
    }
    Ok(out)
}
