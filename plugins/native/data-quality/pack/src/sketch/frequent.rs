//! Which values come often.
//!
//! Counts are kept for some thousand values. When there are more, all counts go down by the
//! median and the ones that reach zero are forgotten (Misra and Gries, 1982, with the larger
//! step of Anderson and others, 2017). Whatever makes up more than one part in two thousand of
//! the column is still there at the end. A second reading then counts exactly.

use std::collections::HashMap;

const MOST: usize = 4_096;

#[derive(Debug, Clone, Default)]
pub struct Frequent {
    counts: HashMap<u128, u64>,
    whole: bool,
}

impl Frequent {
    pub fn new() -> Self {
        Self {
            counts: HashMap::new(),
            whole: true,
        }
    }

    pub fn add(&mut self, hash: u128) {
        *self.counts.entry(hash).or_insert(0) += 1;
        if self.counts.len() > MOST {
            let mut all: Vec<u64> = self.counts.values().copied().collect();
            let (_, middle, _) = all.select_nth_unstable(MOST / 2);
            let step = *middle;
            self.counts.retain(|_, count| {
                *count = count.saturating_sub(step);
                *count > 0
            });
            self.whole = false;
        }
    }

    /// The most frequent values, and whether these are all there are.
    pub fn most(&self, wanted: usize) -> (Vec<u128>, bool) {
        let mut all: Vec<(u64, u128)> = self
            .counts
            .iter()
            .map(|(hash, count)| (*count, *hash))
            .collect();
        all.sort_unstable_by(|a, b| b.cmp(a));
        let whole = self.whole && all.len() <= wanted;
        all.truncate(wanted);
        (all.into_iter().map(|(_, hash)| hash).collect(), whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequent_values_survive_a_flood_of_rare_ones() {
        let mut frequent = Frequent::new();
        let rows = 400_000_u128;
        for row in 0..rows {
            frequent.add(match row % 100 {
                0..5 => 1,
                5 => 2,
                6 if row % 300 == 6 => 3,
                _ => 1_000 + row,
            });
        }
        let (most, whole) = frequent.most(3);
        assert!(!whole);
        assert_eq!(most, [1, 2, 3]);
        assert!(frequent.counts.len() <= MOST);
    }

    #[test]
    fn a_small_set_is_whole() {
        let mut frequent = Frequent::new();
        for value in [5, 6, 5] {
            frequent.add(value);
        }
        assert_eq!(frequent.most(2), (vec![5, 6], true));
        assert_eq!(frequent.most(1), (vec![5], false));
    }
}
