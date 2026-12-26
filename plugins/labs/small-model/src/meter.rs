//! Energy, where the computer lets a program read it.

/// A counter of energy, where the computer lets a program read one. On Linux it counts the whole
/// processor, on a Mac with its own processor only this program, without the graphics processor.
#[derive(Debug, Clone, Copy)]
pub struct Meter;

impl Meter {
    /// Whether the counter also has the graphics processor on the chip.
    pub const SEES_GRAPHICS: bool = cfg!(not(target_os = "macos"));

    pub fn joules(self) -> Option<f64> {
        counter::joules()
    }

    pub fn since(self, before: Option<f64>) -> Option<f64> {
        let (before, now) = (before?, self.joules()?);
        if now >= before {
            Some(now - before)
        } else {
            Some(now + counter::highest()? - before)
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod counter {
    const COUNTER: &str = "/sys/class/powercap/intel-rapl:0/energy_uj";
    const HIGHEST: &str = "/sys/class/powercap/intel-rapl:0/max_energy_range_uj";

    fn read(file: &str) -> Option<f64> {
        let text = std::fs::read_to_string(file).ok()?;
        Some(text.trim().parse::<f64>().ok()? / 1e6)
    }

    pub fn joules() -> Option<f64> {
        read(COUNTER)
    }

    pub fn highest() -> Option<f64> {
        read(HIGHEST)
    }
}

#[cfg(target_os = "macos")]
mod counter {
    const VERSION: libc::c_int = 6;
    /// `struct rusage_info_v6` as whole numbers, with room for what later versions may add.
    const NUMBERS: usize = 128;
    /// Where `ri_energy_nj` stands in it.
    const ENERGY: usize = 42;

    pub fn joules() -> Option<f64> {
        let mut usage = [0_u64; NUMBERS];
        // SAFETY: the kernel writes 464 bytes for this version, and `usage` holds 1024.
        let told =
            unsafe { libc::proc_pid_rusage(libc::getpid(), VERSION, usage.as_mut_ptr().cast()) };
        let nano = usage[ENERGY];
        (told == 0 && nano > 0).then_some(nano as f64 / 1e9)
    }

    pub fn highest() -> Option<f64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Meter;

    #[test]
    fn work_takes_energy_where_it_is_counted() {
        let before = Meter.joules();
        let sum = (0..80_000_000_u64).fold(0, |sum: u64, at| std::hint::black_box(sum ^ at));
        std::hint::black_box(sum);
        if let Some(joules) = Meter.since(before) {
            assert!(joules > 0.0 && joules < 1000.0, "{joules}");
        } else {
            assert_ne!(std::env::consts::OS, "macos", "a Mac counts it");
        }
    }
}
