//! Counts of values between bounds, whatever kind of histogram they came from.

use crate::metrics::{higher, lower};
use crate::model::{Buckets, Exponential, Range};

/// Buckets sorted by their bounds. Buckets of different histograms may overlap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spread {
    pub count: u64,
    pub sum: f64,
    pub smallest: Option<f64>,
    pub largest: Option<f64>,
    /// Lower bound, upper bound and how many values are between them.
    buckets: Vec<(f64, f64, u64)>,
}

pub fn of_buckets(from: &Buckets) -> Spread {
    let mut low = f64::NEG_INFINITY;
    let mut buckets = Vec::with_capacity(from.counts.len());
    for (place, count) in from.counts.iter().enumerate() {
        let high = from.bounds.get(place).copied().unwrap_or(f64::INFINITY);
        if *count > 0 {
            buckets.push((low, high, *count));
        }
        low = high;
    }
    Spread {
        count: from.count,
        sum: from.sum.unwrap_or(0.0),
        smallest: from.smallest,
        largest: from.largest,
        buckets,
    }
}

pub fn of_exponential(from: &Exponential) -> Spread {
    let bound = |place: i64| (place as f64 * (-f64::from(from.scale)).exp2()).exp2();
    let side = |range: &Range, sign: f64| -> Vec<(f64, f64, u64)> {
        range
            .counts
            .iter()
            .zip(i64::from(range.offset)..)
            .filter(|(count, _)| **count > 0)
            .map(|(count, place)| {
                let (near, far) = (bound(place) * sign, bound(place + 1) * sign);
                (near.min(far), near.max(far), *count)
            })
            .collect()
    };
    let mut buckets = side(&from.below, -1.0);
    if from.zeros > 0 {
        buckets.push((0.0, 0.0, from.zeros));
    }
    buckets.extend(side(&from.above, 1.0));
    let mut spread = Spread {
        count: from.count,
        sum: from.sum.unwrap_or(0.0),
        smallest: from.smallest,
        largest: from.largest,
        buckets,
    };
    spread.sort();
    spread
}

impl Spread {
    /// Values without buckets.
    pub fn only(count: u64, sum: f64) -> Self {
        Self {
            count,
            sum,
            ..Self::default()
        }
    }

    pub fn size(&self) -> usize {
        self.buckets.len()
    }

    fn sort(&mut self) {
        self.buckets
            .sort_by(|one, other| one.0.total_cmp(&other.0).then(one.1.total_cmp(&other.1)));
    }

    pub fn add(&mut self, other: Self) {
        self.count += other.count;
        self.sum += other.sum;
        self.smallest = lower(self.smallest, other.smallest);
        self.largest = higher(self.largest, other.largest);
        self.buckets.extend(other.buckets);
        self.sort();
        self.buckets.dedup_by(|next, kept| {
            let same = next.0.total_cmp(&kept.0).is_eq() && next.1.total_cmp(&kept.1).is_eq();
            if same {
                kept.2 += next.2;
            }
            same
        });
    }

    /// What came since `old`. Nothing when a count is smaller than before.
    pub fn minus(&self, old: &Self) -> Option<Self> {
        let count = self.count.checked_sub(old.count)?;
        let mut buckets = Vec::with_capacity(self.buckets.len());
        let mut found = 0;
        for bucket in &self.buckets {
            let before = old
                .buckets
                .binary_search_by(|other| {
                    other
                        .0
                        .total_cmp(&bucket.0)
                        .then(other.1.total_cmp(&bucket.1))
                })
                .ok()
                .map(|place| old.buckets[place].2);
            found += usize::from(before.is_some());
            let more = bucket.2.checked_sub(before.unwrap_or(0))?;
            if more > 0 {
                buckets.push((bucket.0, bucket.1, more));
            }
        }
        // WHY: smallest and largest hold for all values since the start, not for the new ones.
        (found == old.buckets.len()).then_some(Self {
            count,
            sum: self.sum - old.sum,
            smallest: None,
            largest: None,
            buckets,
        })
    }

    /// The value below which this share lies, as if values were spread evenly in their bucket.
    pub fn quantile(&self, share: f64) -> Option<f64> {
        let total: u64 = self.buckets.iter().map(|bucket| bucket.2).sum();
        if total == 0 {
            return None;
        }
        let wanted = share * total as f64;
        let mut below = 0.0;
        for (low, high, count) in &self.buckets {
            let count = *count as f64;
            if below + count < wanted {
                below += count;
                continue;
            }
            let low = match self.smallest {
                Some(smallest) if *low < smallest => smallest.min(*high),
                None if *low == f64::NEG_INFINITY => high.min(0.0),
                _ => *low,
            };
            let high = match self.largest {
                Some(largest) if *high > largest => largest.max(low),
                None if *high == f64::INFINITY => low,
                _ => *high,
            };
            let part = ((wanted - below) / count).clamp(0.0, 1.0);
            return Some(low + (high - low) * part);
        }
        self.buckets.last().map(|bucket| bucket.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantiles_lie_between_the_bounds() {
        let spread = of_buckets(&Buckets {
            count: 100,
            sum: Some(1_000.0),
            smallest: None,
            largest: None,
            bounds: vec![5.0, 10.0, 25.0],
            counts: vec![50, 40, 10, 0],
        });
        assert_eq!(spread.quantile(0.5), Some(5.0));
        assert_eq!(spread.quantile(0.9), Some(10.0));
        assert_eq!(spread.quantile(0.95), Some(17.5));
        assert_eq!(spread.quantile(1.0), Some(25.0));
    }

    #[test]
    fn exponential_buckets_are_close_to_the_values() {
        let scale = 4;
        let base = 2_f64.powf(2_f64.powi(-scale));
        let mut counts = vec![0_u64; 200];
        for value in 1..=1_000 {
            let place = (f64::from(value).ln() / base.ln()).ceil() as usize;
            counts[place.saturating_sub(1)] += 1;
        }
        let spread = of_exponential(&Exponential {
            count: 1_000,
            scale,
            above: Range { offset: 0, counts },
            ..Exponential::default()
        });
        for share in [0.5, 0.9, 0.99] {
            let near = spread.quantile(share).unwrap_or(0.0);
            let exact = share * 1_000.0;
            assert!((near - exact).abs() / exact < 0.05, "{share}: {near}");
        }
    }

    #[test]
    fn a_smaller_count_is_a_restart() {
        let make = |counts: [u64; 3]| {
            of_buckets(&Buckets {
                count: counts.iter().sum(),
                sum: Some(1.0),
                bounds: vec![1.0, 2.0],
                counts: counts.to_vec(),
                ..Buckets::default()
            })
        };
        let more = make([3, 5, 1]).minus(&make([1, 5, 0]));
        assert_eq!(more.map(|more| (more.count, more.size())), Some((3, 2)));
        assert_eq!(make([1, 0, 0]).minus(&make([1, 1, 0])), None);
        assert_eq!(make([9, 0, 0]).minus(&make([1, 1, 0])), None);
    }
}
