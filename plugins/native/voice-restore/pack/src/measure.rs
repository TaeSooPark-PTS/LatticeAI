//! How close a sound is to the clean one.

/// Scale-invariant signal-to-distortion ratio in dB.
pub fn si_sdr(clean: &[f32], sound: &[f32]) -> f64 {
    let sum = |a: &[f32], b: &[f32]| {
        a.iter()
            .zip(b)
            .map(|(a, b)| f64::from(*a) * f64::from(*b))
            .sum::<f64>()
    };
    let scale = sum(clean, sound) / sum(clean, clean).max(1e-12);
    let (mut wanted, mut rest) = (0.0, 0.0);
    for (clean, sound) in clean.iter().zip(sound) {
        let target = scale * f64::from(*clean);
        wanted += target * target;
        rest += (f64::from(*sound) - target).powi(2);
    }
    10.0 * (wanted.max(1e-12) / rest.max(1e-12)).log10()
}

/// Mean level in dB below full scale.
pub fn level(samples: &[f32]) -> f64 {
    let power: f64 = samples
        .iter()
        .map(|sample| f64::from(*sample).powi(2))
        .sum();
    10.0 * (power / samples.len().max(1) as f64 + 1e-12).log10()
}
