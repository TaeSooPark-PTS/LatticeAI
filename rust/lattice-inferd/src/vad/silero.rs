use lattice_harness_api::{HarnessError, HarnessResult};
use ort::session::Session;
use ort::value::Tensor;

use super::SpeechDetector;
use crate::audio::SPEECH_RATE;
use crate::runtime::{engine_error, open_realtime};

/// Samples that Silero judges at a time, 32 ms.
pub const SILERO_WINDOW: usize = 512;
/// Samples of the window before that it wants to see again.
pub const SILERO_CONTEXT: usize = 64;
const STATE: usize = 2 * 128;

/// Silero VAD for 16 kHz, on the processor and the calling thread.
pub struct SileroDetector {
    session: Session,
    input: Vec<f32>,
    state: Vec<f32>,
}

impl SileroDetector {
    pub fn open(model: &[u8]) -> HarnessResult<Self> {
        let session = open_realtime(model)?;
        let names: Vec<&str> = session.inputs().iter().map(|input| input.name()).collect();
        if names != ["input", "state", "sr"] {
            return Err(engine_error("this is not a Silero voice activity model"));
        }
        Ok(Self {
            session,
            input: vec![0.0; SILERO_CONTEXT + SILERO_WINDOW],
            state: vec![0.0; STATE],
        })
    }

    fn infer(&mut self) -> ort::Result<f32> {
        let input = Tensor::from_array(([1, self.input.len()], self.input.clone()))?;
        let state = Tensor::from_array(([2, 1, STATE / 2], self.state.clone()))?;
        let rate = Tensor::from_array(((), vec![i64::from(SPEECH_RATE)]))?;
        let outputs = self.session.run(ort::inputs![
            "input" => input,
            "state" => state,
            "sr" => rate,
        ])?;
        let (_, next) = outputs["stateN"].try_extract_tensor::<f32>()?;
        self.state.clear();
        self.state.extend_from_slice(next);
        let (_, probability) = outputs["output"].try_extract_tensor::<f32>()?;
        Ok(probability.first().copied().unwrap_or(0.0))
    }
}

impl SpeechDetector for SileroDetector {
    fn window(&self) -> usize {
        SILERO_WINDOW
    }

    fn probability(&mut self, window: &[f32]) -> HarnessResult<f32> {
        if window.len() != SILERO_WINDOW {
            return Err(HarnessError::invalid(format!(
                "a voice activity window has {SILERO_WINDOW} samples, not {}",
                window.len()
            )));
        }
        self.input.copy_within(SILERO_WINDOW.., 0);
        self.input.truncate(SILERO_CONTEXT);
        self.input.extend_from_slice(window);
        self.infer().map_err(engine_error)
    }

    fn reset(&mut self) {
        self.input.fill(0.0);
        self.state.fill(0.0);
    }
}
