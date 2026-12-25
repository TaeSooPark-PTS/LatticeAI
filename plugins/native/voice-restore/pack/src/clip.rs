//! Rebuilds the tops of waves that were cut off at a limit.
//!
//! Missing samples follow from the ones around them: speech is well predicted by the samples before
//! it, so the samples that make the prediction error smallest are the most likely ones.

const ORDER: usize = 32;
const AROUND: usize = 512;
const ROUNDS: usize = 10;
/// Longest cut that can be guessed, in samples.
const LONGEST: usize = 400;

/// Limits at which a recording was cut, if it was.
pub fn limits(samples: &[f32]) -> Option<(f32, f32)> {
    let high = samples.iter().copied().fold(0.0, f32::max);
    let low = samples.iter().copied().fold(0.0, f32::min);
    let flat = |limit: f32| {
        let near = |sample: &f32| (sample - limit).abs() <= limit.abs() * 0.000_2;
        samples
            .windows(2)
            .filter(|two| two.iter().all(near))
            .count()
    };
    let cut = high.min(-low) > 0.05 && flat(high) + flat(low) >= 8;
    cut.then_some((low * 0.998, high * 0.998))
}

/// Coefficients that predict a sample from the ones before it.
fn predictor(piece: &[f64]) -> Option<Vec<f64>> {
    let step = std::f64::consts::PI / piece.len() as f64;
    let faded = |(at, sample): (usize, &f64)| sample * ((at as f64 + 0.5) * step).sin().powi(2);
    let samples: Vec<f64> = piece.iter().enumerate().map(faded).collect();
    let mean = |lag: usize| {
        samples[lag..]
            .iter()
            .zip(&samples)
            .map(|(a, b)| a * b)
            .sum::<f64>()
    };
    let correlation: Vec<f64> = (0..=ORDER).map(mean).collect();
    let mut error = correlation[0] * (1.0 + 1e-6);
    if error <= 1e-9 {
        return None;
    }
    let mut a = vec![0.0; ORDER + 1];
    a[0] = 1.0;
    for order in 1..=ORDER {
        let sum: f64 = (0..order).map(|at| a[at] * correlation[order - at]).sum();
        let step = -sum / error;
        let before = a.clone();
        for at in 1..=order {
            a[at] = before[at] + step * before[order - at];
        }
        error *= 1.0 - step * step;
        if error <= 0.0 {
            return None;
        }
    }
    Some(a)
}

/// Solves a symmetric positive system.
fn solve(mut matrix: Vec<Vec<f64>>, mut right: Vec<f64>) -> Option<Vec<f64>> {
    let size = right.len();
    for row in 0..size {
        for column in 0..=row {
            let sum: f64 = (0..column)
                .map(|at| matrix[row][at] * matrix[column][at])
                .sum();
            let value = matrix[row][column] - sum;
            if row == column {
                if value <= 1e-15 {
                    return None;
                }
                matrix[row][row] = value.sqrt();
            } else {
                matrix[row][column] = value / matrix[column][column];
            }
        }
    }
    for row in 0..size {
        let sum: f64 = (0..row).map(|at| matrix[row][at] * right[at]).sum();
        right[row] = (right[row] - sum) / matrix[row][row];
    }
    for row in (0..size).rev() {
        let sum: f64 = (row + 1..size).map(|at| matrix[at][row] * right[at]).sum();
        right[row] = (right[row] - sum) / matrix[row][row];
    }
    Some(right)
}

/// Guesses the marked samples of a piece.
fn guess(piece: &mut [f64], missing: &[usize], limits: (f64, f64)) {
    for _ in 0..ROUNDS {
        let Some(a) = predictor(piece) else {
            return;
        };
        let b: Vec<f64> = (0..=ORDER)
            .map(|lag| (0..=ORDER - lag).map(|at| a[at] * a[at + lag]).sum())
            .collect();
        let lag = |from: usize, to: usize| b.get(from.abs_diff(to)).copied().unwrap_or(0.0);
        let matrix = missing
            .iter()
            .map(|row| missing.iter().map(|column| lag(*row, *column)).collect());
        let right = missing.iter().map(|row| {
            let near = row.saturating_sub(ORDER)..(row + ORDER + 1).min(piece.len());
            let known = near.filter(|at| missing.binary_search(at).is_err());
            -known.map(|at| lag(*row, at) * piece[at]).sum::<f64>()
        });
        let Some(found) = solve(matrix.collect(), right.collect()) else {
            return;
        };
        for (place, value) in missing.iter().zip(found) {
            // WHY: a cut sample was at least as loud as the limit, and hardly more than four times.
            piece[*place] = if piece[*place] > 0.0 {
                value.clamp(limits.1, limits.1 * 4.0)
            } else {
                value.clamp(limits.0 * 4.0, limits.0)
            };
        }
    }
}

/// Rebuilds all cut samples of one channel and gives their number.
pub fn repair(samples: &mut [f32]) -> usize {
    let Some((low, high)) = limits(samples) else {
        return 0;
    };
    let cut: Vec<usize> = (0..samples.len())
        .filter(|at| samples[*at] >= high || samples[*at] <= low)
        .collect();
    let mut repaired = 0;
    let mut start = 0;
    while start < cut.len() {
        let mut end = start + 1;
        while end < cut.len() && cut[end] - cut[end - 1] <= ORDER && end - start < LONGEST {
            end += 1;
        }
        let from = cut[start].saturating_sub(AROUND);
        let to = (cut[end - 1] + AROUND).min(samples.len());
        let mut piece: Vec<f64> = samples[from..to]
            .iter()
            .map(|sample| f64::from(*sample))
            .collect();
        let missing: Vec<usize> = cut[start..end].iter().map(|at| at - from).collect();
        guess(&mut piece, &missing, (f64::from(low), f64::from(high)));
        for at in missing {
            samples[from + at] = piece[at] as f32;
        }
        repaired += end - start;
        start = end;
    }
    repaired
}
