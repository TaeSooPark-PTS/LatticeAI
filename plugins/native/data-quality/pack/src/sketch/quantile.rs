//! Which value stands at which place of the sorted column.
//!
//! This is the KLL sketch of Karnin, Lang and Liberty (2016). Values wait in levels. A full level
//! is sorted and every second value moves up, where it counts twice. The coin that decides
//! between the odd and the even ones is a counter-based generator, so that the same column always
//! gives the same answer. Up to 2,048 values nothing is dropped and quantiles are exact.

const TOP: usize = 2_048;
const SMALLEST: usize = 8;

#[derive(Debug, Clone)]
pub struct Quantiles {
    levels: Vec<Vec<f64>>,
    count: u64,
    coins: u64,
}

impl Default for Quantiles {
    fn default() -> Self {
        Self {
            levels: vec![Vec::new()],
            count: 0,
            coins: 0x9E37_79B9_7F4A_7C15,
        }
    }
}

impl Quantiles {
    /// Adds a number. Anything that is none has to be left out before.
    pub fn add(&mut self, value: f64) {
        self.levels[0].push(value);
        self.count += 1;
        if self.levels[0].len() >= self.capacity(0) {
            self.shrink();
        }
    }

    fn capacity(&self, level: usize) -> usize {
        let depth = self.levels.len() - 1 - level;
        let size = TOP as f64 * (2.0_f64 / 3.0).powi(depth as i32);
        (size as usize).max(SMALLEST)
    }

    fn shrink(&mut self) {
        let mut level = 0;
        while level < self.levels.len() {
            if self.levels[level].len() < self.capacity(level) {
                level += 1;
                continue;
            }
            if level + 1 == self.levels.len() {
                self.levels.push(Vec::new());
            }
            let mut full = std::mem::take(&mut self.levels[level]);
            full.sort_unstable_by(f64::total_cmp);
            // WHY: with an odd number one value stays, so that weights add up to the count.
            if full.len() % 2 == 1 {
                let kept = if self.coin() {
                    full.pop()
                } else {
                    Some(full.remove(0))
                };
                self.levels[level].extend(kept);
            }
            let start = usize::from(self.coin());
            self.levels[level + 1].extend(full.into_iter().skip(start).step_by(2));
            level += 1;
        }
    }

    fn coin(&mut self) -> bool {
        self.coins ^= self.coins << 13;
        self.coins ^= self.coins >> 7;
        self.coins ^= self.coins << 17;
        self.coins & 1 == 1
    }

    /// The share of the column that is at or below each of these values.
    pub fn shares(&self, values: &[f64]) -> Vec<f64> {
        let below = |value: f64| -> u64 {
            self.levels
                .iter()
                .enumerate()
                .map(|(level, held)| {
                    (held.iter().filter(|held| **held <= value).count() as u64) << level
                })
                .sum()
        };
        values
            .iter()
            .map(|value| below(*value) as f64 / self.count.max(1) as f64)
            .collect()
    }

    /// The values at these shares of the column, from 0 to 1.
    pub fn at(&self, shares: &[f64]) -> Vec<f64> {
        let mut weighted: Vec<(f64, u64)> = self
            .levels
            .iter()
            .enumerate()
            .flat_map(|(level, values)| values.iter().map(move |value| (*value, 1 << level)))
            .collect();
        weighted.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let mut ends = Vec::with_capacity(weighted.len());
        let mut end = 0_u64;
        for (_, weight) in &weighted {
            end += weight;
            ends.push(end);
        }
        if weighted.is_empty() {
            return Vec::new();
        }
        let value = |place: u64| {
            let index = ends
                .partition_point(|end| *end <= place)
                .min(weighted.len() - 1);
            weighted[index].0
        };
        shares
            .iter()
            .map(|share| {
                let place = share.clamp(0.0, 1.0) * (self.count - 1) as f64;
                let (low, high) = (value(place.floor() as u64), value(place.ceil() as u64));
                // WHY: between two equal or infinite values there is nothing to divide.
                if low == high || !(high - low).is_finite() {
                    low
                } else {
                    low + (high - low) * place.fract()
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn few_values_are_exact() {
        let mut sketch = Quantiles::default();
        for value in [9.0, 1.0, 4.0, 2.0] {
            sketch.add(value);
        }
        assert_eq!(sketch.at(&[0.0, 0.5, 0.75, 1.0]), [1.0, 3.0, 5.25, 9.0]);
        assert_eq!(sketch.shares(&[0.0, 2.0, 3.0, 9.0]), [0.0, 0.5, 0.5, 1.0]);
        assert!(Quantiles::default().at(&[0.5]).is_empty());
    }

    #[test]
    fn many_values_are_close_in_every_order() {
        let count = 1_000_000_u64;
        let orders: [fn(u64) -> u64; 3] = [|n| n, |n| 999_999 - n, |n| n * 7_368_787 % 1_000_000];
        for order in orders {
            let mut sketch = Quantiles::default();
            for n in 0..count {
                sketch.add(order(n) as f64);
            }
            assert!(sketch.levels.iter().map(Vec::len).sum::<usize>() < 3 * TOP + 200);
            let shares: Vec<f64> = (0..=100).map(|share| f64::from(share) / 100.0).collect();
            for (share, value) in shares.iter().zip(sketch.at(&shares)) {
                let error = (value / count as f64 - share).abs();
                assert!(error < 0.005, "{value} stands at {share}");
            }
        }
    }
}
