//! Which pixels of a new desktop image have to be copied, and what one
//! application may show of them.

use lattice_control_core::coords::PixelRect;
use lattice_control_core::frame::Frame;

const MAX_PATCHES: usize = 64;

/// The part of `a` that lies in `b`.
pub fn overlap(a: PixelRect, b: PixelRect) -> Option<PixelRect> {
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = (a.x + i64::from(a.width)).min(b.x + i64::from(b.width));
    let bottom = (a.y + i64::from(a.height)).min(b.y + i64::from(b.height));
    Some(PixelRect {
        x: left,
        y: top,
        width: u32::try_from(right - left).ok().filter(|size| *size > 0)?,
        height: u32::try_from(bottom - top).ok().filter(|size| *size > 0)?,
    })
}

fn covers(outer: PixelRect, inner: PixelRect) -> bool {
    overlap(outer, inner) == Some(inner)
}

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

/// What has changed inside `bounds`: where something was moved to, and what
/// was drawn. The new image is complete, so where a move came from is covered
/// by what was drawn there.
pub fn patches(bounds: PixelRect, moved_to: &[PixelRect], drawn: &[PixelRect]) -> Vec<PixelRect> {
    let mut kept: Vec<PixelRect> = Vec::new();
    for patch in moved_to.iter().chain(drawn) {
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

/// One window over the captured region, in pixels of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pane {
    pub at: PixelRect,
    /// Whether the captured application owns it.
    pub own: bool,
}

/// Blackens everything the application does not show itself. `panes` run from
/// the window in front to the one at the back.
pub fn only_own(frame: &Frame, panes: &[Pane]) -> Frame {
    let mut out = Frame::solid(frame.width, frame.height, [0, 0, 0, 255]);
    let bounds = PixelRect {
        x: 0,
        y: 0,
        width: frame.width,
        height: frame.height,
    };
    for pane in panes.iter().rev() {
        let Some(at) = overlap(pane.at, bounds) else {
            continue;
        };
        if !pane.own {
            out.fill(at, [0, 0, 0, 255]);
            continue;
        }
        let row = at.width as usize * 4;
        for y in at.y as usize..at.y as usize + at.height as usize {
            let start = (y * frame.width as usize + at.x as usize) * 4;
            out.rgba[start..start + row].copy_from_slice(&frame.rgba[start..start + row]);
        }
    }
    out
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
    fn only_what_changed_inside_the_bounds_is_kept_once() {
        let bounds = rect(0, 0, 100, 100);
        let found = patches(
            bounds,
            &[rect(90, 90, 40, 40)],
            &[
                rect(10, 10, 5, 5),
                rect(0, 0, 50, 50),
                rect(200, 200, 9, 9),
                rect(12, 12, 1, 1),
            ],
        );
        assert_eq!(found, [rect(90, 90, 10, 10), rect(0, 0, 50, 50)]);
        assert!(patches(bounds, &[], &[]).is_empty());
    }

    #[test]
    fn a_flood_of_patches_becomes_one_rectangle() {
        let many: Vec<PixelRect> = (0..100).map(|i| rect(i * 10, i * 10, 2, 2)).collect();
        assert_eq!(
            patches(rect(0, 0, 2000, 2000), &[], &many),
            [rect(0, 0, 992, 992)]
        );
    }

    #[test]
    fn other_windows_and_the_desktop_never_show() {
        let frame = Frame::solid(10, 10, [200, 200, 200, 255]);
        let shown = only_own(
            &frame,
            &[
                Pane {
                    at: rect(4, 4, 2, 2),
                    own: false,
                },
                Pane {
                    at: rect(2, 2, 6, 20),
                    own: true,
                },
                Pane {
                    at: rect(0, 0, 10, 10),
                    own: false,
                },
            ],
        );
        assert_eq!(shown.pixel(2, 2), [200, 200, 200, 255]);
        assert_eq!(shown.pixel(7, 9), [200, 200, 200, 255]);
        assert_eq!(shown.pixel(4, 4), [0, 0, 0, 255]);
        assert_eq!(shown.pixel(0, 0), [0, 0, 0, 255]);
        assert_eq!(only_own(&frame, &[]).pixel(5, 5), [0, 0, 0, 255]);
    }
}
