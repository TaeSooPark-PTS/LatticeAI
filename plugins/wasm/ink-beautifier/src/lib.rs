pub type Point = [f64; 2];
fn dist(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}
#[derive(Debug, PartialEq)]
pub enum Shape {
    Line(Point, Point),
    Arc(Point, Point, Point),
    Node(Point, Point),
    Arrow(Point, Point),
    Table(Point, Point),
}
pub fn normalize(points: &[Point]) -> Option<Shape> {
    let first = *points.first()?;
    let last = *points.last()?;
    let length = points.windows(2).map(|s| dist(s[0], s[1])).sum::<f64>();
    if !length.is_finite() || length <= f64::EPSILON {
        return None;
    }
    let mut samples = vec![first];
    let mut walked = 0.;
    for pair in points.windows(2) {
        let d = dist(pair[0], pair[1]);
        if d == 0. {
            continue;
        }
        while samples.len() < 64 {
            let goal = length * samples.len() as f64 / 64.;
            if goal > walked + d {
                break;
            }
            let t = (goal - walked) / d;
            samples.push(std::array::from_fn(|i| {
                pair[0][i] * (1. - t) + pair[1][i] * t
            }))
        }
        walked += d
    }
    samples.push(last);
    let mid = *samples.get(32)?;
    let mut lo = first;
    let mut hi = first;
    let mut corners = vec![];
    for (i, &p) in samples.iter().enumerate() {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k])
        }
        if i >= 2
            && i + 2 < samples.len()
            && dist(samples[i - 2], samples[i + 2]) < length * 0.052
            && corners.last().is_none_or(|&j| i > j + 3)
        {
            corners.push(i)
        }
    }
    Some(if dist(first, last) > 0.98 * length {
        Shape::Line(first, last)
    } else if corners.len() >= 6 {
        Shape::Table(lo, hi)
    } else if dist(first, last) < length * 0.08 {
        Shape::Node(lo, hi)
    } else if corners.len() >= 2 {
        let tip = points
            .iter()
            .copied()
            .max_by(|a, b| dist(first, *a).total_cmp(&dist(first, *b)))?;
        Shape::Arrow(first, tip)
    } else {
        Shape::Arc(first, mid, last)
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        assert_eq!(
            normalize(&[[0., 0.], [2., 0.], [4., 0.]]),
            Some(Shape::Line([0., 0.], [4., 0.]))
        );
        assert_eq!(normalize(&[[0., 0.]; 4]), None);
        assert!(matches!(
            normalize(&[[0., 0.], [1., 0.], [1., 1.], [0., 1.], [0., 0.]]),
            Some(Shape::Node(..))
        ));
    }
}

pub fn smooth(points: &[Point]) -> Option<Shape> {
    let mut filtered = points.to_vec();
    for (i, w) in points.windows(3).enumerate() {
        let mid = std::array::from_fn(|j| 0.5 * (w[0][j] + w[2][j]));
        if dist(mid, w[1]) < dist(w[0], w[2]) * 0.25 {
            filtered[i + 1] = std::array::from_fn(|j| 0.5 * (mid[j] + w[1][j]));
        }
    }
    normalize(&filtered)
}
#[test]
fn long_stroke() {
    let points: Vec<_> = (0..1000)
        .map(|x| [x as f64, (x % 2) as f64 * 0.1])
        .collect();
    assert!(matches!(smooth(&points), Some(Shape::Line(..))));
}

#[test]
fn handwriting_latency() {
    let points: Vec<_> = (0..1000)
        .map(|i| [i as f64, (i as f64 / 8.).sin()])
        .collect();
    let now = std::time::Instant::now();
    let shape = smooth(&points);
    let elapsed = now.elapsed();
    println!("1000 samples {elapsed:?}");
    assert!(matches!(shape, Some(Shape::Line(..))));
    assert!(elapsed < std::time::Duration::from_millis(8));
}
