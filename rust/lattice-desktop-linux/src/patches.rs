//! Which parts of a picture have to be read again.

use lattice_control_core::coords::PixelRect;

use crate::geometry::{covers, overlap};

const MAX_PATCHES: usize = 64;

fn around(a: PixelRect, b: PixelRect) -> PixelRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = (a.x + i64::from(a.width)).max(b.x + i64::from(b.width));
    let bottom = (a.y + i64::from(a.height)).max(b.y + i64::from(b.height));
    PixelRect {
        x,
        y,
        width: (right - x) as u32,
        height: (bottom - y) as u32,
    }
}

/// What was drawn inside `bounds`, without parts that lie in another one.
pub fn patches(bounds: PixelRect, drawn: &[PixelRect]) -> Vec<PixelRect> {
    let mut kept: Vec<PixelRect> = Vec::new();
    for patch in drawn {
        let Some(patch) = overlap(*patch, bounds) else {
            continue;
        };
        if kept.iter().any(|old| covers(*old, patch)) {
            continue;
        }
        kept.retain(|old| !covers(patch, *old));
        kept.push(patch);
    }
    if kept.len() > MAX_PATCHES {
        return kept.into_iter().reduce(around).into_iter().collect();
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: i64, y: i64, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn patches_are_cut_to_the_picture_and_never_read_twice() {
        let bounds = rect(0, 0, 100, 100);
        let drawn = [
            rect(10, 10, 5, 5),
            rect(0, 0, 50, 50),
            rect(20, 20, 5, 5),
            rect(90, 90, 50, 50),
            rect(200, 0, 5, 5),
        ];
        assert_eq!(
            patches(bounds, &drawn),
            [rect(0, 0, 50, 50), rect(90, 90, 10, 10)]
        );
    }

    #[test]
    fn many_small_patches_become_one_that_holds_them_all() {
        let drawn: Vec<PixelRect> = (0..200).map(|n| rect(n, n, 1, 1)).collect();
        assert_eq!(
            patches(rect(0, 0, 300, 300), &drawn),
            [rect(0, 0, 200, 200)]
        );
    }
}
