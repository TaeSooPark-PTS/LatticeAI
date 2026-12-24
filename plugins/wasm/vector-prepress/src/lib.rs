use geo::{BooleanOps, MultiPolygon, Polygon};
pub enum Op {
    Union,
    Intersection,
    Difference,
    Xor,
}
pub fn boolean(a: &Polygon, b: &Polygon, op: Op) -> MultiPolygon {
    match op {
        Op::Union => a.union(b),
        Op::Intersection => a.intersection(b),
        Op::Difference => a.difference(b),
        Op::Xor => a.xor(b),
    }
}
pub type Point = [f64; 2];
pub fn split(mut curve: [Point; 4], t: f64) -> Option<([Point; 4], [Point; 4])> {
    if !(0.0..=1.0).contains(&t) {
        return None;
    }
    let mut left = curve;
    let mut right = curve;
    for i in 1..4 {
        for j in 0..4 - i {
            curve[j] = std::array::from_fn(|k| curve[j][k] * (1. - t) + curve[j + 1][k] * t)
        }
        left[i] = curve[0];
        right[3 - i] = curve[3 - i]
    }
    Some((left, right))
}
#[derive(Debug, PartialEq)]
pub enum Patch {
    AttachCmykProfile,
    SeparateColors,
    ExtendBleed(usize),
    AddTrimMarks,
    ReviewOverprint,
}
pub fn inspect(
    icc: &[u8],
    channels: [bool; 4],
    bleed_um: [u32; 4],
    required: u32,
    marks: bool,
    white_overprint: bool,
) -> Vec<Patch> {
    let mut result = vec![];
    if icc.len() < 128 || &icc[36..40] != b"acsp" || &icc[16..20] != b"CMYK" {
        result.push(Patch::AttachCmykProfile)
    }
    if channels.contains(&false) {
        result.push(Patch::SeparateColors)
    }
    for (i, b) in bleed_um.iter().enumerate() {
        if *b < required {
            result.push(Patch::ExtendBleed(i))
        }
    }
    if !marks {
        result.push(Patch::AddTrimMarks)
    }
    if white_overprint {
        result.push(Patch::ReviewOverprint)
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let (a, b) = split([[0., 0.], [1., 2.], [2., 2.], [3., 0.]], 0.5).unwrap();
        assert_eq!(a[3], b[0]);
        assert_eq!(a[3], [1.5, 1.5]);
        assert_eq!(inspect(&[], [false; 4], [0; 4], 3000, false, true).len(), 8);
    }
}
