//! Large sets of linear equations whose matrix is symmetric and positive.

/// Conjugate gradients, with the diagonal as a rough inverse. `apply` multiplies with the matrix.
/// `x` holds the first guess and then the answer. Answers how many steps it took.
pub fn conjugate(
    apply: impl Fn(&[f64], &mut [f64]),
    diagonal: &[f64],
    right: &[f64],
    x: &mut [f64],
    close: f64,
    most: usize,
) -> usize {
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let mut moved = vec![0.0; x.len()];
    apply(x, &mut moved);
    let mut rest: Vec<f64> = right.iter().zip(&moved).map(|(b, m)| b - m).collect();
    let mut eased: Vec<f64> = rest.iter().zip(diagonal).map(|(r, d)| r / d).collect();
    let mut way = eased.clone();
    let mut left = dot(&rest, &eased);
    let goal = close * close * dot(right, right).max(1e-30);
    for step in 0..most {
        if dot(&rest, &rest) <= goal {
            return step;
        }
        apply(&way, &mut moved);
        let curve = dot(&way, &moved);
        if curve <= 0.0 {
            return step;
        }
        let length = left / curve;
        for (x, way) in x.iter_mut().zip(&way) {
            *x += length * way;
        }
        for (rest, moved) in rest.iter_mut().zip(&moved) {
            *rest -= length * moved;
        }
        for ((eased, rest), diagonal) in eased.iter_mut().zip(&rest).zip(diagonal) {
            *eased = rest / diagonal;
        }
        let now = dot(&rest, &eased);
        let keep = now / left;
        left = now;
        for (way, eased) in way.iter_mut().zip(&eased) {
            *way = eased + keep * *way;
        }
    }
    most
}
