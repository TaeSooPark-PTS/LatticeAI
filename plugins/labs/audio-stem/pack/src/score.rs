//! How well a separated part matches the true one, as the public contests for this work count it:
//! the ratio of the true sound to the error for each second, and the middle of all seconds.

/// Ratio in dB for each second in which every part can be heard.
pub fn seconds(truth: &[Vec<f32>], found: &[Vec<f32>], second: usize) -> Vec<Vec<f64>> {
    let length = truth
        .iter()
        .chain(found)
        .map(Vec::len)
        .min()
        .unwrap_or_default();
    let mut ratios = vec![Vec::new(); truth.len()];
    for start in (0..length / second).map(|number| number * second) {
        let own = start..start + second;
        let silent = |part: &Vec<f32>| part[own.clone()].iter().all(|sample| *sample == 0.0);
        if truth.iter().chain(found).any(silent) {
            continue;
        }
        for (ratios, (truth, found)) in ratios.iter_mut().zip(truth.iter().zip(found)) {
            ratios.push(ratio(&truth[own.clone()], &found[own.clone()]));
        }
    }
    ratios
}

fn ratio(truth: &[f32], found: &[f32]) -> f64 {
    let (mut wanted, mut error) = (0.0, 0.0);
    for (truth, found) in truth.iter().zip(found) {
        let (truth, found) = (f64::from(*truth), f64::from(*found));
        wanted += truth * truth;
        error += (found - truth).powi(2);
    }
    10.0 * (wanted / error.max(1e-20)).log10()
}

pub fn middle(values: &[f64]) -> Option<f64> {
    let mut values = values.to_vec();
    values.sort_by(f64::total_cmp);
    let half = values.len() / 2;
    let high = values.get(half)?;
    Some(if values.len() % 2 == 1 {
        *high
    } else {
        (values[half - 1] + high) / 2.0
    })
}
