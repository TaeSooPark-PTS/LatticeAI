//! Curves and surfaces through poles, kept exactly as a file gives them.

use crate::solid::{minus, plus, size, Point};

#[derive(Debug, Clone, PartialEq)]
pub struct SplineCurve {
    pub degree: usize,
    pub poles: Vec<Point>,
    /// The words of the file about form, closing and crossing itself.
    pub words: [String; 3],
    pub counts: Vec<usize>,
    pub knots: Vec<f64>,
    pub spacing: String,
    /// Empty when all poles weigh the same.
    pub weights: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SplineSurface {
    pub degrees: [usize; 2],
    pub poles: Vec<Vec<Point>>,
    pub words: [String; 4],
    pub counts: [Vec<usize>; 2],
    pub knots: [Vec<f64>; 2],
    pub spacing: String,
    pub weights: Vec<Vec<f64>>,
}

/// Whether knots and poles fit together.
pub fn fits(degree: usize, poles: usize, counts: &[usize], knots: &[f64]) -> bool {
    let sum: usize = counts
        .iter()
        .fold(0, |sum, count| sum.saturating_add(*count));
    (1..=25).contains(&degree)
        && counts.len() == knots.len()
        && knots.windows(2).all(|pair| pair[0] < pair[1])
        && counts.iter().all(|count| (1..=degree + 1).contains(count))
        && sum == poles + degree + 1
        && poles > degree
}

impl SplineCurve {
    pub fn sound(&self) -> bool {
        fits(self.degree, self.poles.len(), &self.counts, &self.knots)
            && (self.weights.is_empty() || self.weights.len() == self.poles.len())
            && self.weights.iter().all(|weight| *weight > 0.0)
    }

    fn all_knots(&self) -> Vec<f64> {
        let own = self.knots.iter().zip(&self.counts);
        own.flat_map(|(knot, count)| std::iter::repeat_n(*knot, *count))
            .collect()
    }

    /// Where the curve starts and ends.
    pub fn range(&self) -> (f64, f64) {
        let knots = self.all_knots();
        (knots[self.degree], knots[self.poles.len()])
    }

    pub fn at(&self, along: f64) -> Point {
        let (knots, degree) = (self.all_knots(), self.degree);
        let along = along.clamp(knots[degree], knots[self.poles.len()]);
        let last = self.poles.len() - 1;
        let span = (degree..=last)
            .rfind(|index| knots[*index] <= along && knots[*index] < knots[index + 1])
            .unwrap_or(last);
        let mut own: Vec<(Point, f64)> = (span - degree..=span)
            .map(|index| {
                let weight = self.weights.get(index).copied().unwrap_or(1.0);
                (self.poles[index].map(|part| part * weight), weight)
            })
            .collect();
        for round in 1..=degree {
            for index in (round..=degree).rev() {
                let left = knots[span - degree + index];
                let right = knots[span + 1 + index - round];
                let part = (along - left) / (right - left);
                let (before, now) = (own[index - 1], own[index]);
                own[index] = (
                    plus(before.0.map(|own| own * (1.0 - part)), now.0, part),
                    before.1 * (1.0 - part) + now.1 * part,
                );
            }
        }
        let (place, weight) = own[degree];
        place.map(|part| part / weight)
    }

    /// The parameter whose place comes closest to another place.
    pub fn along(&self, place: Point) -> f64 {
        let (low, high) = self.range();
        let away = |along: f64| size(minus(self.at(along), place));
        let steps = (self.knots.len() * 8).clamp(32, 2_000);
        let at = |step: usize| low + (high - low) * step as f64 / steps as f64;
        let nearest = (0..=steps).min_by(|a, b| away(at(*a)).total_cmp(&away(at(*b))));
        let nearest = nearest.unwrap_or(0);
        let mut left = at(nearest.saturating_sub(1));
        let mut right = at((nearest + 1).min(steps));
        for _ in 0..80 {
            let third = (right - left) / 3.0;
            if away(left + third) < away(right - third) {
                right -= third;
            } else {
                left += third;
            }
        }
        let middle = (left + right) / 2.0;
        let ends = [low, high, middle];
        let best = ends
            .into_iter()
            .min_by(|a, b| away(*a).total_cmp(&away(*b)));
        best.unwrap_or(middle)
    }
}

impl SplineSurface {
    pub fn sound(&self) -> bool {
        let wide = self.poles.first().map_or(0, Vec::len);
        self.poles.iter().all(|row| row.len() == wide)
            && fits(
                self.degrees[0],
                self.poles.len(),
                &self.counts[0],
                &self.knots[0],
            )
            && fits(self.degrees[1], wide, &self.counts[1], &self.knots[1])
            && (self.weights.is_empty()
                || self.weights.len() == self.poles.len()
                    && self.weights.iter().all(|row| row.len() == wide))
    }
}
