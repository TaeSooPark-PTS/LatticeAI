//! Frames and their exact times.
//!
//! A frame is named by its number. Its time is the presentation time stamp that the file gives it,
//! counted in ticks of the file, so nothing is ever rounded to a frame rate.

use lattice_pack_sdk::{PackError, PackResult};

const MICROS: i128 = 1_000_000;

/// Length of one tick: `num / den` seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick {
    pub num: u32,
    pub den: u32,
}

/// Time stamps of all frames, in the order they are shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frames {
    pub tick: Tick,
    pts: Vec<i64>,
    /// Time stamp at which the last frame ends.
    end: i64,
    /// Where the file begins, in microseconds of its own clock.
    start_us: i64,
}

fn rounded(value: i128, by: i128) -> i128 {
    (2 * value + by).div_euclid(2 * by)
}

impl Frames {
    /// `pts` may come in any order; `last_length` is the length of the last frame in ticks.
    pub fn new(tick: Tick, mut pts: Vec<i64>, last_length: i64, start_us: i64) -> PackResult<Self> {
        if tick.num == 0 || tick.den == 0 {
            return Err(PackError::invalid("the video has no clock"));
        }
        pts.sort_unstable();
        if pts.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err(PackError::unsupported(
                "two frames of the video have the same time stamp",
            ));
        }
        let Some(last) = pts.last() else {
            return Err(PackError::invalid("the video has no frames"));
        };
        let usual = pts
            .windows(2)
            .last()
            .map_or(1, |pair| pair[1].saturating_sub(pair[0]));
        let length = if last_length > 0 { last_length } else { usual };
        let end = last.saturating_add(length);
        Ok(Self {
            tick,
            pts,
            end,
            start_us,
        })
    }

    pub fn count(&self) -> u64 {
        self.pts.len() as u64
    }

    /// Time stamp where frame `number` begins. The number after the last one gives the end.
    pub fn pts(&self, number: u64) -> i64 {
        usize::try_from(number)
            .ok()
            .and_then(|number| self.pts.get(number))
            .copied()
            .unwrap_or(self.end)
    }

    /// Number of the frame with exactly this time stamp.
    pub fn exactly(&self, pts: i64) -> Option<u64> {
        self.pts.binary_search(&pts).ok().map(|place| place as u64)
    }

    /// Time of a time stamp since the beginning of the file.
    fn us(&self, pts: i64) -> i64 {
        let ticks = i128::from(pts) * i128::from(self.tick.num) * MICROS;
        let us = rounded(ticks, i128::from(self.tick.den)) - i128::from(self.start_us);
        i64::try_from(us).unwrap_or(i64::MAX)
    }

    /// Microseconds from the beginning of the file to the beginning of a frame.
    pub fn begins_us(&self, number: u64) -> i64 {
        self.us(self.pts(number))
    }

    pub fn begins_ms(&self, number: u64) -> u64 {
        u64::try_from(rounded(i128::from(self.begins_us(number)), 1_000)).unwrap_or(0)
    }

    /// The frame that is on the screen at this time.
    pub fn shown_at(&self, ms: u64) -> Option<u64> {
        let us = i64::try_from(ms.checked_mul(1_000)?).ok()?;
        if us >= self.us(self.end) {
            return None;
        }
        let after = self.pts.partition_point(|pts| self.us(*pts) <= us);
        Some(after.saturating_sub(1) as u64)
    }

    /// The border between two frames that is nearest to a time. 0 is before the first frame.
    pub fn border_near(&self, us: i64) -> u64 {
        let after = self.pts.partition_point(|pts| self.us(*pts) < us) as u64;
        let before = after.saturating_sub(1);
        if us.abs_diff(self.begins_us(before)) <= us.abs_diff(self.begins_us(after)) {
            before
        } else {
            after
        }
    }

    /// Sound sample that belongs to the beginning of a frame.
    pub fn sample_at(&self, number: u64, rate: u32) -> u64 {
        let samples = i128::from(self.begins_us(number)) * i128::from(rate);
        u64::try_from(rounded(samples, MICROS)).unwrap_or(0)
    }

    /// Seconds on the clock of the file, halfway between a frame and the one before it.
    ///
    /// A decoder that drops everything earlier than this starts with exactly that frame.
    pub fn just_before(&self, number: u64) -> Option<String> {
        let before = number.checked_sub(1)?;
        let sum = i128::from(self.pts(before)) + i128::from(self.pts(number));
        let us = rounded(
            sum * i128::from(self.tick.num) * MICROS,
            2 * i128::from(self.tick.den),
        );
        let sign = if us < 0 { "-" } else { "" };
        let us = us.unsigned_abs();
        Some(format!("{sign}{}.{:06}", us / 1_000_000, us % 1_000_000))
    }

    pub fn duration_ms(&self) -> u64 {
        self.begins_ms(self.count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film() -> PackResult<Frames> {
        let tick = Tick {
            num: 1_001,
            den: 24_000,
        };
        Frames::new(tick, vec![0, 2, 1, 4], 1, 0)
    }

    #[test]
    fn times_follow_the_stamps_and_not_a_frame_rate() -> PackResult<()> {
        let film = film()?;
        assert_eq!(film.count(), 4);
        assert_eq!(film.begins_us(1), 41_708);
        assert_eq!(film.begins_us(3), 166_833);
        assert_eq!(film.duration_ms(), 209);
        assert_eq!(film.shown_at(41), Some(0));
        assert_eq!(film.shown_at(42), Some(1));
        assert_eq!(film.shown_at(150), Some(2));
        assert_eq!(film.shown_at(209), None);
        assert_eq!(film.exactly(4), Some(3));
        assert_eq!(film.exactly(3), None);
        assert_eq!(film.just_before(0), None);
        assert_eq!(film.just_before(3).as_deref(), Some("0.125125"));
        assert_eq!(film.border_near(0), 0);
        assert_eq!(film.border_near(30_000), 1);
        assert_eq!(film.border_near(9_000_000), 4);
        assert_eq!(film.sample_at(1, 48_000), 2_002);
        Ok(())
    }

    #[test]
    fn a_file_may_begin_late_on_its_own_clock() -> PackResult<()> {
        let tick = Tick {
            num: 1,
            den: 90_000,
        };
        let late = Frames::new(tick, vec![126_000, 129_600], 3_600, 1_400_000)?;
        assert_eq!(late.begins_ms(0), 0);
        assert_eq!(late.begins_ms(1), 40);
        assert_eq!(late.just_before(1).as_deref(), Some("1.420000"));
        Ok(())
    }

    #[test]
    fn broken_clocks_are_refused() {
        let tick = Tick { num: 1, den: 25 };
        assert!(Frames::new(tick, vec![], 1, 0).is_err());
        assert!(Frames::new(tick, vec![1, 1], 1, 0).is_err());
        assert!(Frames::new(Tick { num: 1, den: 0 }, vec![1], 1, 0).is_err());
    }
}
