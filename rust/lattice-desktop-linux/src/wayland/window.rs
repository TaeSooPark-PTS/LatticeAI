//! Which window the person picked.
//!
//! The compositor gives its picture and no name. The programs tell about their
//! windows, so the one whose size fits the picture is the shared one. Two that
//! fit cannot be told apart, and then nothing is assumed.

use lattice_control_core::coords::PixelRect;
use lattice_harness_api::{HarnessError, HarnessResult};

use crate::atspi::Framed;
use crate::geometry::Pixel;

/// The widest shadow that a program draws around its window, on both sides
/// together.
const WIDEST: f64 = 120.0;
/// Shadows are nearly as wide beside a window as above and below it.
const UNEVEN: f64 = 8.0;
/// A size is rounded once by the program and once by the compositor.
const ROUNDED: f64 = 1.5;
const STEPS: u32 = 4;
const LARGEST: f64 = 4.0;

/// Where a window lies in its picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placement {
    /// Pixels for each unit of the program.
    pub(crate) scale: f64,
    pub(crate) bounds: PixelRect,
}

/// The shared window as its program describes it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Picked {
    pub(crate) window: Framed,
    pub(crate) placement: Placement,
}

fn margins(picture: (u32, u32), window: (u32, u32), scale: f64) -> Option<(f64, f64)> {
    let across = f64::from(picture.0) / scale - f64::from(window.0);
    let down = f64::from(picture.1) / scale - f64::from(window.1);
    let fits = |margin: f64| (-ROUNDED..=WIDEST).contains(&margin);
    (fits(across) && fits(down) && (across - down).abs() <= UNEVEN)
        .then_some((across.max(0.0), down.max(0.0)))
}

/// Finds the place of a window in the picture. `largest` is the largest scale
/// of the monitors.
pub(crate) fn placement(
    picture: (u32, u32),
    window: (u32, u32),
    largest: u32,
) -> Option<Placement> {
    let (scale, (across, down)) = (STEPS..=largest.max(1) * STEPS)
        .map(|step| f64::from(step) / f64::from(STEPS))
        .filter_map(|scale| Some((scale, margins(picture, window, scale)?)))
        .min_by(|(_, a), (_, b)| (a.0 + a.1).total_cmp(&(b.0 + b.1)))?;
    let pixels = |units: f64| (units * scale).round();
    Some(Placement {
        scale,
        bounds: PixelRect {
            x: pixels(across / 2.0) as i64,
            y: pixels(down / 2.0) as i64,
            width: (pixels(window.0.into()) as u32).min(picture.0),
            height: (pixels(window.1.into()) as u32).min(picture.1),
        },
    })
}

/// Picks the shared window among all that are shown. `known` is the window that
/// was found before, which then is the only one that counts.
pub(crate) fn pick(
    shown: Vec<Framed>,
    known: Option<&(String, String)>,
    picture: (u32, u32),
    largest: u32,
) -> HarnessResult<Picked> {
    let refused = |reason| Err(HarnessError::denied("window", reason));
    let mut fitting = shown
        .into_iter()
        .filter(|window| known.is_none_or(|known| window.key == *known))
        .filter_map(|window| {
            let placement = placement(picture, window.size, largest)?;
            Some(Picked { window, placement })
        });
    match (fitting.next(), fitting.next(), known) {
        (Some(only), None, _) => Ok(only),
        (Some(_), Some(_), _) => {
            refused("several windows have the size of the shared one, so it cannot be told apart")
        }
        (None, _, Some(_)) => refused("the shared window is hidden or changes its size"),
        (None, _, None) => refused(
            "no program tells about the shared window; \
             it has to be started while assistive technologies are on",
        ),
    }
}

/// Learns the scale of the input server from where the pointer came out after
/// it was sent to `wanted`. `None` means that no other scale explains it.
pub(crate) fn corrected(scale: f64, wanted: Pixel, found: Pixel) -> Option<f64> {
    let (wanted, found) = if wanted.x >= wanted.y {
        (wanted.x, found.x)
    } else {
        (wanted.y, found.y)
    };
    let steps = f64::from(STEPS);
    let real = (scale * found as f64 / wanted as f64 * steps).round() / steps;
    let known = (1.0..=LARGEST).contains(&real) && (real - scale).abs() > f64::EPSILON;
    known.then_some(real)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(name: &str, size: (u32, u32)) -> Framed {
        Framed {
            key: (name.into(), "/1".into()),
            pid: 7,
            title: name.into(),
            size,
            active: true,
        }
    }

    fn found(picture: (u32, u32), window: (u32, u32), largest: u32) -> Option<(f64, i64, i64)> {
        placement(picture, window, largest)
            .map(|place| (place.scale, place.bounds.x, place.bounds.y))
    }

    #[test]
    fn a_window_is_found_with_and_without_its_shadow() {
        assert_eq!(found((552, 549), (552, 549), 1), Some((1.0, 0, 0)));
        assert_eq!(found((328, 429), (300, 400), 1), Some((1.0, 14, 15)));
        assert_eq!(found((1104, 1098), (552, 549), 2), Some((2.0, 0, 0)));
        assert_eq!(found((492, 644), (300, 400), 2), Some((1.5, 21, 22)));
    }

    #[test]
    fn another_shape_or_a_scale_that_no_monitor_has_fits_nothing() {
        assert_eq!(found((552, 549), (552, 400), 2), None);
        assert_eq!(found((552, 549), (560, 549), 2), None);
        assert_eq!(found((1104, 1098), (552, 549), 1), None);
        assert_eq!(found((800, 800), (600, 600), 1), None);
        assert_eq!(found((0, 0), (600, 600), 1), None);
    }

    #[test]
    fn a_pointer_that_came_out_elsewhere_tells_the_scale() {
        let at = |x, y| Pixel { x, y };
        assert_eq!(corrected(1.0, at(100, 80), at(200, 160)), Some(2.0));
        assert_eq!(corrected(2.0, at(40, 100), at(30, 75)), Some(1.5));
        assert_eq!(corrected(1.0, at(100, 80), at(104, 80)), None);
        assert_eq!(corrected(1.0, at(100, 80), at(900, 80)), None);
        assert_eq!(corrected(1.0, at(0, 0), at(30, 0)), None);
    }

    #[test]
    fn two_windows_of_one_size_are_never_guessed() {
        let two = || vec![window("a", (500, 400)), window("b", (510, 410))];
        assert!(pick(two(), None, (520, 420), 1).is_err());
        let known = ("b".to_string(), "/1".to_string());
        let picked = pick(two(), Some(&known), (520, 420), 1).expect("the known one");
        assert_eq!(picked.window.title, "b");
        assert!(pick(two(), Some(&known), (900, 420), 1).is_err());
        assert!(pick(vec![window("a", (500, 400))], Some(&known), (520, 420), 1).is_err());
        assert!(pick(Vec::new(), None, (520, 420), 1).is_err());
    }
}
