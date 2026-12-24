use lattice_harness_api::{HarnessError, HarnessResult};
use ort::session::Session;
use ort::value::{DynValue, Tensor};

use super::text::readable;
use super::Synthesizer;
use crate::models::InstalledModel;
use crate::runtime::{engine_error, open_shared};

pub const DURATION_FILE: &str = "duration.onnx";
pub const TEXT_FILE: &str = "text.onnx";
pub const STEPS_FILE: &str = "steps.onnx";
pub const SPEECH_FILE: &str = "speech.onnx";
pub const INDEX_FILE: &str = "index.bin";
pub const STYLE_FILE: &str = "styles.bin";

/// The languages that the model reads.
pub const LANGUAGES: &[&str] = &[
    "ar", "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hi", "hr", "hu", "id", "it",
    "ja", "ko", "lt", "lv", "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "tr", "uk", "vi",
];

const RATE: u32 = 44_100;
/// Samples that one step of the hidden sound stands for.
const CHUNK: usize = 512 * 6;
const HIDDEN: usize = 144;
/// Refinement passes. Fewer are faster and rougher.
const PASSES: usize = 8;
/// A little faster than the recordings that the model learned from.
const SPEED: f32 = 1.05;
const LONGEST_SECONDS: f32 = 60.0;
const HEADER: usize = 48;

/// One way of speaking, as two tables that the model takes.
struct Style {
    speech: Tensor<f32>,
    duration: Tensor<f32>,
}

/// Supertonic 3, which reads 31 languages.
pub struct Supertonic {
    duration: Session,
    text: Session,
    steps: Session,
    speech: Session,
    index: Vec<i32>,
    style: Style,
}

fn floats(bytes: &[u8]) -> impl Iterator<Item = f32> + '_ {
    bytes
        .chunks_exact(4)
        .map(|cell| f32::from_le_bytes([cell[0], cell[1], cell[2], cell[3]]))
}

fn read_style(bytes: &[u8], voice: usize) -> HarnessResult<Style> {
    let broken = || HarnessError::invalid("the voice file is broken or has no such voice");
    let (header, body) = bytes.split_at_checked(HEADER).ok_or_else(broken)?;
    let sizes: Vec<usize> = header
        .chunks_exact(8)
        .filter_map(|cell| cell.try_into().ok())
        .filter_map(|cell| usize::try_from(i64::from_le_bytes(cell)).ok())
        .filter(|size| (1..=4_096).contains(size))
        .collect();
    let [voices, rows, width, same, duration_rows, duration_width] = sizes.as_slice() else {
        return Err(broken());
    };
    let (large, small) = (rows * width, duration_rows * duration_width);
    if voices != same || voice >= *voices || body.len() != 4 * voices * (large + small) {
        return Err(broken());
    }
    let table =
        |from: usize, count: usize| -> Vec<f32> { floats(body).skip(from).take(count).collect() };
    let speech = table(voice * large, large);
    let duration = table(voices * large + voice * small, small);
    Ok(Style {
        speech: Tensor::from_array(([1, *rows, *width], speech)).map_err(engine_error)?,
        duration: Tensor::from_array(([1, *duration_rows, *duration_width], duration))
            .map_err(engine_error)?,
    })
}

/// Evenly random numbers turned into a bell curve. The seed is fixed, so that the same text
/// always sounds the same.
struct Noise(u64);

impl Noise {
    fn even(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32 + 1.0) / 16_777_217.0
    }

    fn next(&mut self) -> f32 {
        let radius = (-2.0 * self.even().ln()).sqrt();
        radius * (std::f32::consts::TAU * self.even()).cos()
    }
}

impl Supertonic {
    /// Opens the model with one of its voices, counted from 0.
    pub fn open(model: &InstalledModel, voice: usize) -> HarnessResult<Self> {
        let index = model
            .read(INDEX_FILE)?
            .chunks_exact(4)
            .map(|cell| i32::from_le_bytes([cell[0], cell[1], cell[2], cell[3]]))
            .collect();
        Ok(Self {
            style: read_style(&model.read(STYLE_FILE)?, voice)?,
            index,
            duration: open_shared(&model.read(DURATION_FILE)?)?,
            text: open_shared(&model.read(TEXT_FILE)?)?,
            steps: open_shared(&model.read(STEPS_FILE)?)?,
            speech: open_shared(&model.read(SPEECH_FILE)?)?,
        })
    }

    fn tokens(&self, text: &str, language: &str) -> Vec<i64> {
        readable(text, language)
            .chars()
            .filter_map(|letter| self.index.get(letter as usize))
            .filter(|token| **token >= 0)
            .map(|token| i64::from(*token))
            .collect()
    }

    fn infer(
        &mut self,
        tokens: Vec<i64>,
        cancelled: &dyn Fn() -> bool,
    ) -> ort::Result<Option<Vec<f32>>> {
        let count = tokens.len();
        let tokens = Tensor::from_array(([1, count], tokens))?;
        let text_mask = Tensor::from_array(([1, 1, count], vec![1.0_f32; count]))?;
        let seconds = {
            let outputs = self.duration.run(ort::inputs![
                "text_ids" => &tokens,
                "style_dp" => &self.style.duration,
                "text_mask" => &text_mask,
            ])?;
            let (_, seconds) = outputs["duration"].try_extract_tensor::<f32>()?;
            seconds.first().copied().unwrap_or(0.0) / SPEED
        };
        if !(seconds > 0.0 && seconds <= LONGEST_SECONDS) {
            return Ok(Some(Vec::new()));
        }
        let mut outputs = self.text.run(ort::inputs![
            "text_ids" => &tokens,
            "style_ttl" => &self.style.speech,
            "text_mask" => &text_mask,
        ])?;
        let meaning = outputs.remove("text_emb");
        drop(outputs);
        let samples = (seconds * RATE as f32) as usize;
        let length = samples.div_ceil(CHUNK);
        let mask = Tensor::from_array(([1, 1, length], vec![1.0_f32; length]))?;
        let mut noise = Noise(0x9E37_79B9_7F4A_7C15);
        let noise = (0..HIDDEN * length)
            .map(|_| noise.next())
            .collect::<Vec<_>>();
        let mut hidden: DynValue = Tensor::from_array(([1, HIDDEN, length], noise))?.into_dyn();
        let total = Tensor::from_array(([1_usize], vec![PASSES as f32]))?;
        for pass in 0..PASSES {
            if cancelled() {
                return Ok(None);
            }
            let Some(meaning) = &meaning else {
                break;
            };
            let current = Tensor::from_array(([1_usize], vec![pass as f32]))?;
            let mut outputs = self.steps.run(ort::inputs![
                "noisy_latent" => &hidden,
                "text_emb" => meaning,
                "style_ttl" => &self.style.speech,
                "latent_mask" => &mask,
                "text_mask" => &text_mask,
                "current_step" => current,
                "total_step" => &total,
            ])?;
            if let Some(next) = outputs.remove("denoised_latent") {
                hidden = next;
            }
        }
        if cancelled() {
            return Ok(None);
        }
        let outputs = self.speech.run(ort::inputs!["latent" => &hidden])?;
        let (_, sound) = outputs["wav_tts"].try_extract_tensor::<f32>()?;
        Ok(Some(sound.iter().take(samples).copied().collect()))
    }
}

impl Synthesizer for Supertonic {
    fn rate(&self) -> u32 {
        RATE
    }

    fn synthesize(
        &mut self,
        text: &str,
        language: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> HarnessResult<Option<Vec<f32>>> {
        if !LANGUAGES.contains(&language) {
            return Err(HarnessError::unsupported(format!(
                "this voice does not read the language {language}"
            )));
        }
        let tokens = self.tokens(text, language);
        self.infer(tokens, cancelled).map_err(engine_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_file_is_checked_before_use() {
        let mut file: Vec<u8> = [2_i64, 1, 2, 2, 1, 1]
            .iter()
            .flat_map(|size| size.to_le_bytes())
            .collect();
        file.extend((0..6_u8).flat_map(|value| f32::from(value).to_le_bytes()));
        let style = read_style(&file, 1).expect("style");
        assert_eq!(style.speech.extract_tensor().1, [2.0, 3.0]);
        assert_eq!(style.duration.extract_tensor().1, [5.0]);
        assert!(read_style(&file, 2).is_err());
        assert!(read_style(&file[..file.len() - 1], 0).is_err());
        assert!(read_style(&file[..20], 0).is_err());
        file[0] = 0xFF;
        assert!(read_style(&file, 0).is_err());
    }

    #[test]
    fn the_noise_has_the_shape_of_a_bell() {
        let mut noise = Noise(1);
        let values: Vec<f32> = (0..20_000).map(|_| noise.next()).collect();
        let mean = values.iter().sum::<f32>() / 20_000.0;
        let spread = values.iter().map(|value| value * value).sum::<f32>() / 20_000.0;
        assert!(mean.abs() < 0.03 && (spread - 1.0).abs() < 0.05);
    }
}
