//! Where a window was, and whether it may go back there.

use serde::{Deserialize, Serialize};

pub const LEAST: (f32, f32) = (1024.0, 720.0);
pub const USUAL: (f32, f32) = (1440.0, 920.0);
const MOST: f32 = 16_384.0;
/// The height at which a title bar can be taken with the pointer.
const GRIP: f32 = 16.0;
/// The share of a screen that its bars leave to a window.
const FREE: f32 = 0.9;

/// A rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    fn holds(&self, x: f32, y: f32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// How a window is opened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opening {
    /// `None` leaves the position to the system.
    pub position: Option<(f32, f32)>,
    pub size: (f32, f32),
    pub maximized: bool,
}

/// What is remembered of a window that was closed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// `None` when the system does not tell, as on Wayland.
    #[serde(default)]
    pub position: Option<(f32, f32)>,
    pub size: (f32, f32),
    #[serde(default)]
    pub maximized: bool,
}

/// The part of `size` that every screen can show with its bars, as far as the layout allows.
fn fitting(size: (f32, f32), screens: &[Area]) -> (f32, f32) {
    let most = |whole: f32, side: fn(&Area) -> f32| {
        screens
            .iter()
            .map(|screen| side(screen) * FREE)
            .fold(whole, f32::min)
    };
    (
        most(size.0, |screen| screen.width).max(LEAST.0),
        most(size.1, |screen| screen.height).max(LEAST.1),
    )
}

impl Place {
    /// Goes back to a screen that is still there, and is never smaller than the layout allows.
    pub fn opening(place: Option<Self>, screens: &[Area]) -> Opening {
        let Some(place) = place.filter(Self::is_sane) else {
            return Opening {
                position: None,
                size: fitting(USUAL, screens),
                maximized: false,
            };
        };
        let size = (place.size.0.max(LEAST.0), place.size.1.max(LEAST.1));
        let position = place.position.filter(|(x, y)| {
            let grip = (x + size.0 / 2.0, y + GRIP);
            screens.iter().any(|screen| screen.holds(grip.0, grip.1))
        });
        Opening {
            position,
            size,
            maximized: place.maximized,
        }
    }

    fn is_sane(&self) -> bool {
        let (x, y) = self.position.unwrap_or_default();
        x.is_finite()
            && y.is_finite()
            && (1.0..MOST).contains(&self.size.0)
            && (1.0..MOST).contains(&self.size.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 1728.0,
        height: 1117.0,
    };
    const BESIDE: Area = Area {
        x: 1728.0,
        y: -200.0,
        width: 2560.0,
        height: 1440.0,
    };

    fn place(x: f32, y: f32) -> Place {
        Place {
            position: Some((x, y)),
            size: (1200.0, 800.0),
            maximized: false,
        }
    }

    #[test]
    fn a_window_returns_only_to_a_screen_that_is_still_there() {
        let back = |at: Place, screens: &[Area]| Place::opening(Some(at), screens).position;
        assert_eq!(back(place(100.0, 50.0), &[LAPTOP]), Some((100.0, 50.0)));
        let far = place(2000.0, -150.0);
        assert_eq!(back(far, &[LAPTOP, BESIDE]), Some((2000.0, -150.0)));
        assert_eq!(back(far, &[LAPTOP]), None);
        assert_eq!(back(place(100.0, 1200.0), &[LAPTOP]), None);
        assert_eq!(back(place(100.0, 50.0), &[]), None);
    }

    #[test]
    fn a_first_window_fits_a_small_screen() {
        let screen = |width, height| Area {
            width,
            height,
            ..LAPTOP
        };
        let first = |screens: &[Area]| Place::opening(None, screens).size;
        assert_eq!(first(&[screen(1366.0, 768.0)]), (1366.0 * FREE, LEAST.1));
        assert_eq!(first(&[screen(1024.0, 768.0)]), LEAST);
        assert_eq!(first(&[LAPTOP, screen(1280.0, 1024.0)]), (1152.0, 920.0));
        assert_eq!(first(&[]), USUAL);
    }

    #[test]
    fn a_size_never_breaks_the_layout() {
        let small = Place {
            size: (300.0, 200.0),
            ..place(0.0, 0.0)
        };
        assert_eq!(Place::opening(Some(small), &[LAPTOP]).size, LEAST);
        for size in [(f32::NAN, 800.0), (0.0, 800.0), (1.0e9, 800.0)] {
            let broken = Place {
                size,
                ..place(0.0, 0.0)
            };
            assert_eq!(Place::opening(Some(broken), &[LAPTOP]).size, USUAL);
        }
        assert_eq!(Place::opening(None, &[LAPTOP]).size, USUAL);
    }
}
