//! How far a reading is from the truth.

use std::collections::HashMap;

/// Fewest changes that turn one list into the other.
pub fn distance<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (line, one) in a.iter().enumerate() {
        let mut corner = row[0];
        row[0] = line + 1;
        for (at, other) in b.iter().enumerate() {
            let change = corner + usize::from(one != other);
            corner = row[at + 1];
            row[at + 1] = change.min(corner + 1).min(row[at] + 1);
        }
    }
    row[b.len()]
}

/// BLEU-4 over all pairs of a reference and a reading, from 0 to 1.
pub fn bleu(pairs: &[(Vec<&str>, Vec<&str>)]) -> f64 {
    let (mut wanted, mut given) = (0, 0);
    let mut hits = [(0_u64, 0_u64); 4];
    for (reference, found) in pairs {
        wanted += reference.len();
        given += found.len();
        for (size, (hit, all)) in (1..).zip(&mut hits) {
            let mut known: HashMap<&[&str], u64> = HashMap::new();
            for part in reference.windows(size) {
                *known.entry(part).or_default() += 1;
            }
            for part in found.windows(size) {
                *all += 1;
                if let Some(left) = known.get_mut(part).filter(|left| **left > 0) {
                    *left -= 1;
                    *hit += 1;
                }
            }
        }
    }
    // WHY: formulas shorter than four parts have no longer sequences that could be right or wrong.
    let used: Vec<f64> = hits
        .iter()
        .filter(|(_, all)| *all > 0)
        .map(|(hit, all)| *hit as f64 / *all as f64)
        .collect();
    if used.is_empty() || used.contains(&0.0) {
        return 0.0;
    }
    let mean = used.iter().map(|share| share.ln()).sum::<f64>() / used.len() as f64;
    let short = (1.0 - wanted as f64 / given as f64).min(0.0);
    (mean + short).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(distance(&['가', '나', '다'], &['가', '다']), 1);
        assert_eq!(distance::<char>(&[], &['a']), 1);
        let words = |text: &'static str| text.split(' ').collect::<Vec<_>>();
        assert!((bleu(&[(words("a b c d e"), words("a b c d e"))]) - 1.0).abs() < 1e-12);
        let found = bleu(&[(words("a b c d e"), words("a b c d x"))]);
        let expected = (0.8_f64 * 0.75 * (2.0 / 3.0) * 0.5).powf(0.25);
        assert!((found - expected).abs() < 1e-12);
        assert!(
            (bleu(&[(words("a b c d e f"), words("a b c d e"))]) - (-0.2_f64).exp()).abs() < 1e-12
        );
        assert!(bleu(&[(words("a b"), words("c d"))]).abs() < 1e-12);
    }
}
