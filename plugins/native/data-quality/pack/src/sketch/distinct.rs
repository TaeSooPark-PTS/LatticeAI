//! How many different values there are.
//!
//! Hashes are kept while there are few, and the count is exact. After that a HyperLogLog with
//! 2^14 registers takes over, whose standard error is 0.8 percent. It is read with the estimator
//! of Ertl (2017), which needs no table of corrections.

use std::collections::HashSet;

const BITS: u32 = 14;
const REGISTERS: usize = 1 << BITS;
/// Bits of a hash that count the leading zeros.
const REST: u32 = 64 - BITS;

#[derive(Debug, Clone)]
pub struct Distinct {
    exact: Option<HashSet<u64>>,
    most: usize,
    registers: Vec<u8>,
}

impl Distinct {
    /// Counts exactly up to `most` values.
    pub fn new(most: usize) -> Self {
        Self {
            exact: Some(HashSet::new()),
            most,
            registers: Vec::new(),
        }
    }

    pub fn add(&mut self, hash: u128) {
        let hash = hash as u64;
        if let Some(seen) = &mut self.exact {
            seen.insert(hash);
            if seen.len() <= self.most {
                return;
            }
            self.registers = vec![0; REGISTERS];
            for hash in self.exact.take().into_iter().flatten() {
                self.register(hash);
            }
            return;
        }
        self.register(hash);
    }

    fn register(&mut self, hash: u64) {
        let place = (hash >> REST) as usize;
        let zeros = ((hash << BITS) | (1 << (BITS - 1))).leading_zeros() as u8 + 1;
        let register = &mut self.registers[place];
        *register = zeros.max(*register);
    }

    /// The number, and whether it is exact.
    pub fn count(&self) -> (u64, bool) {
        match &self.exact {
            Some(seen) => (seen.len() as u64, true),
            None => (self.estimate().round() as u64, false),
        }
    }

    fn estimate(&self) -> f64 {
        let m = REGISTERS as f64;
        let mut heights = [0_u32; REST as usize + 2];
        for register in &self.registers {
            heights[usize::from(*register)] += 1;
        }
        let last = REST as usize + 1;
        let mut sum = m * tau(1.0 - f64::from(heights[last]) / m);
        for height in heights[1..last].iter().rev() {
            sum = 0.5 * (sum + f64::from(*height));
        }
        sum += m * sigma(f64::from(heights[0]) / m);
        m / (2.0 * std::f64::consts::LN_2) * m / sum
    }
}

fn sigma(share: f64) -> f64 {
    if share >= 1.0 {
        return f64::INFINITY;
    }
    let (mut x, mut y, mut z) = (share, 1.0, share);
    loop {
        x *= x;
        let before = z;
        z += x * y;
        y += y;
        if z == before {
            return z;
        }
    }
}

fn tau(share: f64) -> f64 {
    if share <= 0.0 || share >= 1.0 {
        return 0.0;
    }
    let (mut x, mut y, mut z) = (share, 1.0, 1.0 - share);
    loop {
        x = x.sqrt();
        let before = z;
        y *= 0.5;
        z -= (1.0 - x) * (1.0 - x) * y;
        if z == before {
            return z / 3.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::text;

    #[test]
    fn small_sets_are_exact_and_large_ones_close() {
        let mut errors = Vec::new();
        for count in [
            0_u64, 1, 999, 1_000, 1_001, 5_000, 20_000, 60_000, 300_000, 1_000_000,
        ] {
            let mut distinct = Distinct::new(1_000);
            for value in 0..count {
                let hash = text(&format!("value {value}"));
                distinct.add(hash);
                distinct.add(hash);
            }
            let (found, exact) = distinct.count();
            assert_eq!(exact, count <= 1_000);
            if exact {
                assert_eq!(found, count);
            } else {
                let error = found as f64 / count as f64 - 1.0;
                assert!(error.abs() < 0.03, "{found} instead of {count}");
                errors.push(error * error);
            }
        }
        let typical = (errors.iter().sum::<f64>() / errors.len() as f64).sqrt();
        assert!(typical < 0.013, "{typical}");
    }
}
