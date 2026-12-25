//! Energy, where the computer lets a program read it.

use std::path::Path;

/// A counter of energy, where the computer lets a program read one.
#[derive(Debug, Clone, Copy)]
pub struct Meter;

const COUNTER: &str = "/sys/class/powercap/intel-rapl:0/energy_uj";
const HIGHEST: &str = "/sys/class/powercap/intel-rapl:0/max_energy_range_uj";

impl Meter {
    fn read(file: &str) -> Option<f64> {
        let text = std::fs::read_to_string(Path::new(file)).ok()?;
        Some(text.trim().parse::<f64>().ok()? / 1e6)
    }

    pub fn joules(self) -> Option<f64> {
        Self::read(COUNTER)
    }

    pub fn since(self, before: Option<f64>) -> Option<f64> {
        let (before, now) = (before?, self.joules()?);
        if now >= before {
            Some(now - before)
        } else {
            Some(now + Self::read(HIGHEST)? - before)
        }
    }
}
