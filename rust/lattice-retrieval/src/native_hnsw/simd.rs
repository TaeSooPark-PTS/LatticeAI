pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    let len = a.len().min(b.len());
    let (a, b) = (&a[..len], &b[..len]);
    let (left, left_tail) = a.as_chunks::<8>();
    let (right, right_tail) = b.as_chunks::<8>();
    let tail: f32 = left_tail.iter().zip(right_tail).map(|(x, y)| x * y).sum();
    let mut lanes = [0.0f32; 8];
    for (x, y) in left.iter().zip(right) {
        for ((lane, p), q) in lanes.iter_mut().zip(x).zip(y) {
            *lane += p * q;
        }
    }
    ((lanes[0] + lanes[4]) + (lanes[1] + lanes[5]))
        + ((lanes[2] + lanes[6]) + (lanes[3] + lanes[7]))
        + tail
}

pub fn normalize(raw: &[f32]) -> Vec<f32> {
    let norm = raw
        .iter()
        .map(|x| f64::from(*x) * f64::from(*x))
        .sum::<f64>()
        .sqrt();
    if norm <= 1e-12 {
        return vec![0.0; raw.len()];
    }
    let inv = (1.0 / norm) as f32;
    raw.iter().map(|x| *x * inv).collect()
}

pub fn dot_scalar(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_wide_dot_matches_the_scalar_reference_for_every_tail_length() {
        for len in 0..40 {
            let a: Vec<f32> = (0..len).map(|i| (i as f32 * 0.37).sin()).collect();
            let b: Vec<f32> = (0..len).map(|i| (i as f32 * 0.11).cos()).collect();
            assert!((dot(&a, &b) - dot_scalar(&a, &b)).abs() < 1e-4, "len {len}");
        }
    }

    #[test]
    fn normalize_yields_unit_length_and_keeps_zero_vectors_zero() {
        let unit = normalize(&[3.0, 4.0]);
        assert!((dot(&unit, &unit) - 1.0).abs() < 1e-6);
        assert_eq!(normalize(&[0.0, 0.0]), vec![0.0, 0.0]);
    }
}
