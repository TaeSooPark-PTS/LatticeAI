//! Counts over time, in bars whose width follows from what comes in.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::clock::utc;

const SECOND: u64 = 1_000_000_000;
/// Every width is a multiple of the one before, so that bars can be put together.
const WIDTHS: [u64; 22] = [
    SECOND / 1_000,
    SECOND / 500,
    SECOND / 100,
    SECOND / 50,
    SECOND / 10,
    SECOND / 5,
    SECOND,
    5 * SECOND,
    15 * SECOND,
    30 * SECOND,
    60 * SECOND,
    300 * SECOND,
    900 * SECOND,
    1_800 * SECOND,
    3_600 * SECOND,
    3 * 3_600 * SECOND,
    6 * 3_600 * SECOND,
    12 * 3_600 * SECOND,
    86_400 * SECOND,
    7 * 86_400 * SECOND,
    28 * 86_400 * SECOND,
    364 * 86_400 * SECOND,
];

/// Something that can be counted together.
pub trait Add {
    fn add(&mut self, other: Self);
}

pub struct Bars<T> {
    most: u64,
    width: usize,
    offset: i64,
    bars: BTreeMap<u64, T>,
}

#[derive(Debug, Serialize)]
pub struct Bar<T> {
    /// When the bar starts.
    pub time: Option<String>,
    #[serde(flatten)]
    pub counts: T,
}

/// Bars without anything in them are left out.
#[derive(Debug, Serialize)]
pub struct Shown<T> {
    pub width_ms: u64,
    pub bars: Vec<Bar<T>>,
}

impl<T: Default + Add> Bars<T> {
    /// Days start where the offset of the user says.
    pub fn new(most: usize, offset_minutes: i32) -> Self {
        Self {
            most: most.max(1) as u64,
            width: 0,
            offset: i64::from(offset_minutes) * 60 * SECOND as i64,
            bars: BTreeMap::new(),
        }
    }

    /// Makes the bars at least so many nanoseconds wide.
    pub fn at_least(mut self, nanoseconds: u64) -> Self {
        while self.width + 1 < WIDTHS.len() && WIDTHS[self.width] < nanoseconds {
            self.width += 1;
        }
        self
    }

    /// Records without a time are in no bar.
    pub fn add(&mut self, time: u64, value: T) {
        if time == 0 {
            return;
        }
        let local = time.saturating_add_signed(self.offset);
        self.bars
            .entry(local / WIDTHS[self.width])
            .or_default()
            .add(value);
        while self.width + 1 < WIDTHS.len() && self.span() > self.most {
            let times = WIDTHS[self.width + 1] / WIDTHS[self.width];
            self.width += 1;
            for (at, value) in std::mem::take(&mut self.bars) {
                self.bars.entry(at / times).or_default().add(value);
            }
        }
    }

    pub fn width_seconds(&self) -> f64 {
        WIDTHS[self.width] as f64 / SECOND as f64
    }

    fn span(&self) -> u64 {
        match (self.bars.first_key_value(), self.bars.last_key_value()) {
            (Some((first, _)), Some((last, _))) => last - first + 1,
            _ => 0,
        }
    }

    pub fn show(self) -> Shown<T> {
        self.show_as(|value| value)
    }

    pub fn show_as<U>(self, form: impl Fn(T) -> U) -> Shown<U> {
        let width = WIDTHS[self.width];
        Shown {
            width_ms: width / 1_000_000,
            bars: self
                .bars
                .into_iter()
                .map(|(at, counts)| Bar {
                    time: utc((at * width).saturating_add_signed(-self.offset)),
                    counts: form(counts),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Serialize)]
    struct Count {
        n: u64,
    }

    impl Add for Count {
        fn add(&mut self, other: Self) {
            self.n += other.n;
        }
    }

    #[test]
    fn bars_grow_with_the_time() {
        let mut bars = Bars::new(10, 540);
        for step in 0..100_000_u64 {
            bars.add(
                1_700_000_000 * SECOND + step * 1_000_000_000,
                Count { n: 1 },
            );
        }
        let shown = bars.show();
        assert!(shown.bars.len() <= 10);
        assert_eq!(shown.width_ms, 3 * 3_600_000);
        assert_eq!(
            shown.bars.iter().map(|bar| bar.counts.n).sum::<u64>(),
            100_000
        );
        assert!(shown.bars[1]
            .time
            .as_ref()
            .is_some_and(|time| time.ends_with(":00:00Z")));
    }
}
