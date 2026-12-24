//! Frame rates and SMPTE timecode.

use lattice_pack_sdk::{PackError, PackResult};

const DAY_SECONDS: f64 = 86_400.0;

/// Frames per second as a fraction, because 29.97 is really 30000/1001.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub numerator: u32,
    pub denominator: u32,
}

const RATES: [(&str, u32, u32); 9] = [
    ("23.976", 24_000, 1_001),
    ("24", 24, 1),
    ("25", 25, 1),
    ("29.97", 30_000, 1_001),
    ("30", 30, 1),
    ("48", 48, 1),
    ("50", 50, 1),
    ("59.94", 60_000, 1_001),
    ("60", 60, 1),
];

impl Rate {
    pub fn parse(name: &str) -> PackResult<Self> {
        RATES
            .iter()
            .find(|(known, _, _)| *known == name)
            .map(|&(_, numerator, denominator)| Self {
                numerator,
                denominator,
            })
            .ok_or_else(|| PackError::invalid(format!("unknown frame rate `{name}`")))
    }

    /// The usual rate next to a measured one, within 0.04 percent.
    pub fn near(value: f64) -> Option<Self> {
        RATES
            .iter()
            .map(|&(_, numerator, denominator)| Self {
                numerator,
                denominator,
            })
            .find(|rate| (rate.fps() / value - 1.0).abs() < 4e-4)
    }

    pub fn name(self) -> String {
        RATES
            .iter()
            .find(|(_, numerator, denominator)| {
                (*numerator, *denominator) == (self.numerator, self.denominator)
            })
            .map_or_else(
                || format!("{:.3}", self.fps()),
                |(name, _, _)| (*name).into(),
            )
    }

    pub fn fps(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator)
    }

    /// Frames that timecode counts per second.
    pub fn nominal(self) -> u64 {
        u64::from(self.numerator.div_ceil(self.denominator))
    }

    /// Frame numbers that drop-frame timecode skips each minute.
    fn dropped(self) -> Option<u64> {
        (self.denominator == 1_001 && self.nominal().is_multiple_of(30))
            .then(|| self.nominal() / 15)
    }

    pub fn frame_at(self, seconds: f64) -> i64 {
        (seconds * self.fps()).round() as i64
    }

    pub fn seconds_at(self, frame: i64) -> f64 {
        frame as f64 / self.fps()
    }
}

/// A place in the day, counted in frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timecode {
    pub frame: u64,
    pub rate: Rate,
    pub drop: bool,
}

impl Timecode {
    /// Reads `HH:MM:SS:FF`. A `;` or `.` before the frames means drop-frame.
    pub fn parse(text: &str, rate: Rate) -> PackResult<Self> {
        let problem = |reason: &str| PackError::invalid(format!("timecode `{text}` {reason}"));
        let drop = text.contains([';', '.']);
        let parts: Vec<u64> = text
            .split([':', ';', '.'])
            .map(|part| match part.len() {
                1 | 2 => part.parse().ok(),
                _ => None,
            })
            .collect::<Option<_>>()
            .ok_or_else(|| problem("is not HH:MM:SS:FF"))?;
        let [hours, minutes, seconds, frames] = parts[..] else {
            return Err(problem("is not HH:MM:SS:FF"));
        };
        if hours > 23 || minutes > 59 || seconds > 59 || frames >= rate.nominal() {
            return Err(problem("is out of range"));
        }
        let mut frame = ((hours * 60 + minutes) * 60 + seconds) * rate.nominal() + frames;
        if drop {
            let skipped = rate
                .dropped()
                .ok_or_else(|| problem("drops frames, but its frame rate does not"))?;
            if seconds == 0 && frames < skipped && !minutes.is_multiple_of(10) {
                return Err(problem("does not exist in drop-frame"));
            }
            let total = hours * 60 + minutes;
            frame -= skipped * (total - total / 10);
        }
        Ok(Self { frame, rate, drop })
    }

    /// Seconds since midnight.
    pub fn seconds(self) -> f64 {
        self.rate.seconds_at(self.frame as i64)
    }

    pub fn later(self, frames: u64) -> Self {
        Self {
            frame: self.frame + frames,
            ..self
        }
    }
}

impl std::fmt::Display for Timecode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let nominal = self.rate.nominal();
        let mut frame = self.frame;
        let skipped = self.rate.dropped().filter(|_| self.drop);
        if let Some(skipped) = skipped {
            let per_minute = nominal * 60 - skipped;
            let per_ten = per_minute * 10 + skipped;
            let (tens, rest) = (frame / per_ten, frame % per_ten);
            frame += skipped * 9 * tens;
            if rest >= nominal * 60 {
                frame += skipped * (1 + (rest - nominal * 60) / per_minute);
            }
        }
        let seconds = frame / nominal;
        write!(
            formatter,
            "{:02}:{:02}:{:02}{}{:02}",
            seconds / 3_600 % 24,
            seconds / 60 % 60,
            seconds % 60,
            if skipped.is_some() { ';' } else { ':' },
            frame % nominal
        )
    }
}

/// Difference of two times of day, across midnight when that is shorter.
pub fn apart(seconds: f64, reference: f64) -> f64 {
    let difference = (seconds - reference).rem_euclid(DAY_SECONDS);
    if difference > DAY_SECONDS / 2.0 {
        difference - DAY_SECONDS
    } else {
        difference
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_frame_keeps_up_with_the_clock() -> PackResult<()> {
        let rate = Rate::parse("29.97")?;
        let hour = Timecode::parse("01:00:00;00", rate)?;
        assert_eq!(hour.frame, 107_892);
        assert!((hour.seconds() - 3_600.0).abs() < 0.004);
        assert_eq!(Timecode::parse("01:00:00:00", rate)?.frame, 108_000);
        for name in ["29.97", "59.94"] {
            let rate = Rate::parse(name)?;
            let mut previous = String::new();
            for frame in 0..80_000 {
                let code = Timecode {
                    frame,
                    rate,
                    drop: true,
                };
                let text = code.to_string();
                assert_eq!(Timecode::parse(&text, rate)?, code, "{text}");
                assert!(text > previous, "{previous} {text}");
                previous = text;
            }
        }
        Ok(())
    }

    #[test]
    fn refuses_what_does_not_exist() -> PackResult<()> {
        for (text, rate) in [
            ("00:01:00;00", "29.97"),
            ("00:00:00;00", "25"),
            ("00:00:00:25", "25"),
            ("24:00:00:00", "25"),
            ("00:00:00", "25"),
            ("aa:00:00:00", "25"),
            ("+1:00:00:001", "25"),
        ] {
            assert!(Timecode::parse(text, Rate::parse(rate)?).is_err(), "{text}");
        }
        assert_eq!(apart(10.0, 86_390.0), 20.0);
        assert_eq!(apart(86_390.0, 10.0), -20.0);
        Ok(())
    }
}
