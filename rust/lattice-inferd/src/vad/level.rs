use lattice_harness_api::HarnessResult;

use super::SpeechDetector;

/// A detector that only measures loudness. It needs no model, and cannot tell speech from
/// other sound: use it where the user holds a key to talk, and in tests.
#[derive(Debug, Clone)]
pub struct LevelDetector {
    window: usize,
    threshold: f32,
}

impl LevelDetector {
    /// Reports speech for windows louder than `decibels` below full scale.
    pub fn new(window: usize, decibels: f32) -> Self {
        Self {
            window: window.max(1),
            threshold: 10_f32.powf(-decibels.abs() / 20.0),
        }
    }
}

impl SpeechDetector for LevelDetector {
    fn window(&self) -> usize {
        self.window
    }

    fn probability(&mut self, window: &[f32]) -> HarnessResult<f32> {
        let power: f32 = window.iter().map(|sample| sample * sample).sum();
        let level = (power / window.len().max(1) as f32).sqrt();
        Ok((level / (2.0 * self.threshold)).clamp(0.0, 1.0))
    }

    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loud_windows_pass_the_middle_and_quiet_ones_do_not() {
        let mut detector = LevelDetector::new(4, 40.0);
        assert!(detector.probability(&[0.1; 4]).expect("level") > 0.5);
        assert!(detector.probability(&[0.001; 4]).expect("level") < 0.5);
        assert_eq!(detector.probability(&[]).expect("level"), 0.0);
    }
}
