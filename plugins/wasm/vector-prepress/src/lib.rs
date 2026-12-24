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
    if separate(icc, &[[255; 3]]).is_none() {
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

pub fn separate(icc: &[u8], rgb: &[[u8; 3]]) -> Option<Vec<[u8; 4]>> {
    use moxcms::{ColorProfile, Layout};
    if icc.get(16..20)? != b"CMYK" {
        return None;
    }
    let target = ColorProfile::new_from_slice(icc).ok()?;
    let transform = ColorProfile::new_srgb()
        .create_transform_8bit(Layout::Rgb, &target, Layout::Rgba, Default::default())
        .ok()?;
    let mut out = vec![[0; 4]; rgb.len()];
    transform
        .transform(rgb.as_flattened(), out.as_flattened_mut())
        .ok()?;
    Some(out)
}
#[test]
fn printer() {
    assert!(separate(&[0; 128], &[[0; 3]]).is_none());
    {
        let profile = printer_profile();
        let inks = separate(&profile, &[[255; 3], [0; 3], [255, 0, 0]]).unwrap();
        assert_ne!(inks[0], inks[1]);
        assert!(inks[2][1] > inks[2][0]);
        assert_eq!(
            inspect(
                &profile,
                [true; 4],
                [3000, 1000, 3000, 3000],
                3000,
                false,
                true
            ),
            [
                Patch::ExtendBleed(1),
                Patch::AddTrimMarks,
                Patch::ReviewOverprint
            ]
        );
    }
}
#[cfg(test)]
fn printer_profile() -> Vec<u8> {
    let mut p = vec![0u8; 144 + 48];
    p[8] = 2;
    p[12..24].copy_from_slice(b"prtrCMYKLab ");
    p[36..40].copy_from_slice(b"acsp");
    p[68..80].copy_from_slice(&[0, 0, 246, 214, 0, 1, 0, 0, 0, 0, 211, 45]);
    p[131] = 1;
    p[132..136].copy_from_slice(b"B2A0");
    p[139] = 144;
    p[144..148].copy_from_slice(b"mft1");
    p[152..155].copy_from_slice(&[3, 4, 2]);
    for i in [157, 173, 189] {
        p[i] = 1
    }
    for _ in 0..3 {
        p.extend(0..=255)
    }
    for l in [0, 255] {
        for a in [0, 255] {
            for b in [0, 255] {
                p.extend([255 - a, a, b, 255 - l]);
            }
        }
    }
    for _ in 0..4 {
        p.extend(0..=255)
    }
    let n = p.len() as u32;
    p[..4].copy_from_slice(&n.to_be_bytes());
    p[140..144].copy_from_slice(&(n - 144).to_be_bytes());
    p
}

pub fn polygons(a: Vec<Point>, b: Vec<Point>, op: Op) -> Option<Vec<Vec<Vec<Point>>>> {
    if a.len() < 3 || b.len() < 3 {
        return None;
    }
    let polygon = |p: Vec<Point>| Polygon::new(p.into(), vec![]);
    Some(
        boolean(&polygon(a), &polygon(b), op)
            .iter()
            .map(|p| {
                std::iter::once(p.exterior())
                    .chain(p.interiors())
                    .map(|r| r.0.iter().map(|c| [c.x, c.y]).collect())
                    .collect()
            })
            .collect(),
    )
}
pub mod paths;
