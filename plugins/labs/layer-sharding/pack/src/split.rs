//! Where to cut a model in two, from what was measured on both computers.

use serde::{Deserialize, Serialize};

/// Below this gain over one computer the second one is not worth it.
pub const WORTH: f64 = 1.5;
/// Pieces that are on their way at the same time.
pub const WINDOW: usize = 4;

/// What was measured before the cut. All times are seconds for one word.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Costs {
    pub layers: usize,
    /// One layer here, and one on the other computer.
    pub own_layer: f64,
    pub other_layer: f64,
    /// The tables that words go in and out through. They stay here.
    pub ends: f64,
    /// There and back, without the work.
    pub trip: f64,
    /// Layers that fit into the memory of each.
    pub own_most: usize,
    pub other_most: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Cut {
    /// Layers that stay here. The other computer runs the rest.
    pub own: usize,
    /// Expected seconds for one word, over all texts.
    pub seconds: f64,
}

impl Costs {
    /// Seconds for one word on this computer, when the whole model fits.
    pub fn alone(&self) -> Option<f64> {
        let layers = self.layers as f64;
        (self.layers <= self.own_most).then_some(self.own_layer * layers + self.ends)
    }

    /// With several texts both computers work at once, and the slower one sets the pace. With
    /// one text they take turns, so that a second computer only adds the way to it.
    pub fn with(&self, own: usize, texts: usize) -> f64 {
        let here = self.own_layer * own as f64 + self.ends;
        let there = self.other_layer * (self.layers - own) as f64;
        let around = here + there + self.trip;
        here.max(there).max(around / texts.clamp(1, WINDOW) as f64)
    }

    /// The fastest cut that fits into both memories.
    pub fn best(&self, texts: usize) -> Option<Cut> {
        (1..self.layers)
            .filter(|own| *own <= self.own_most && self.layers - own <= self.other_most)
            .map(|own| Cut {
                own,
                seconds: self.with(own, texts),
            })
            .min_by(|a, b| a.seconds.total_cmp(&b.seconds))
    }

    /// How much faster the cut is than this computer alone, or nothing when it cannot do it alone.
    pub fn gain(&self, cut: &Cut) -> Option<f64> {
        self.alone().map(|alone| alone / cut.seconds)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVEN: Costs = Costs {
        layers: 32,
        own_layer: 0.01,
        other_layer: 0.01,
        ends: 0.0,
        trip: 0.002,
        own_most: 32,
        other_most: 32,
    };

    #[test]
    fn two_equal_computers_share_evenly_and_nearly_double() {
        let cut = EVEN.best(4);
        assert_eq!(cut.map(|cut| cut.own), Some(16));
        let gain = cut.and_then(|cut| EVEN.gain(&cut));
        assert!(gain.is_some_and(|gain| gain > 1.9), "{gain:?}");
    }

    #[test]
    fn one_text_gets_no_faster() {
        let gain = EVEN.best(1).and_then(|cut| EVEN.gain(&cut));
        assert!(gain.is_some_and(|gain| gain < 1.0), "{gain:?}");
    }

    #[test]
    fn a_faster_computer_gets_more_and_a_slow_way_costs_the_gain() {
        let quick = Costs {
            other_layer: 0.0025,
            ..EVEN
        };
        assert!(quick.best(4).is_some_and(|cut| cut.own < 9));
        let far = Costs { trip: 2.0, ..EVEN };
        let gain = far.best(4).and_then(|cut| far.gain(&cut));
        assert!(gain.is_some_and(|gain| gain < WORTH), "{gain:?}");
    }

    #[test]
    fn a_model_that_fits_nowhere_alone_is_cut_where_it_fits() {
        let large = Costs {
            own_most: 12,
            other_most: 22,
            ..EVEN
        };
        assert_eq!(large.alone(), None);
        assert!(large
            .best(4)
            .is_some_and(|cut| (10..=12).contains(&cut.own)));
        let larger = Costs {
            own_most: 8,
            ..large
        };
        assert_eq!(larger.best(4), None);
    }
}
