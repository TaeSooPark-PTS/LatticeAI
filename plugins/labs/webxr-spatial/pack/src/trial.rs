//! Whether people find their way in space at least as well as on a plane.

use serde::{Deserialize, Serialize};

/// Fewer answers than this on either side say nothing.
pub const ENOUGH: usize = 40;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub question: usize,
    pub chosen: usize,
    pub seconds: f64,
}

/// What one person answered in one go.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sitting {
    /// Random, so that the same sitting counts once.
    pub id: String,
    /// Whether it was done in a headset.
    pub headset: bool,
    pub answers: Vec<Answer>,
}

/// An answer after it was held against the question.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub deep: bool,
    pub right: bool,
    pub seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Side {
    pub answers: usize,
    pub right_percent: Option<f64>,
    /// Median over the right answers.
    pub seconds: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    TooFew,
    Behind,
    NotBehind,
}

fn rounded(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub fn side(marks: &[Mark], deep: bool) -> Side {
    let own: Vec<_> = marks.iter().filter(|mark| mark.deep == deep).collect();
    let mut times: Vec<f64> = own
        .iter()
        .filter(|mark| mark.right)
        .map(|mark| mark.seconds)
        .collect();
    times.sort_by(f64::total_cmp);
    let middle = times.len() / 2;
    let seconds = match times.len() {
        0 => None,
        count if count % 2 == 0 => Some((times[middle - 1] + times[middle]) / 2.0),
        _ => Some(times[middle]),
    };
    let right = times.len() as f64 * 100.0 / own.len().max(1) as f64;
    Side {
        answers: own.len(),
        right_percent: (!own.is_empty()).then(|| rounded(right)),
        seconds: seconds.map(rounded),
    }
}

/// Space is behind when it is slower or less often right.
pub fn verdict(deep: &Side, flat: &Side) -> Verdict {
    if deep.answers < ENOUGH || flat.answers < ENOUGH {
        return Verdict::TooFew;
    }
    match (deep.seconds, flat.seconds) {
        (Some(slow), Some(quick)) if slow <= quick && deep.right_percent >= flat.right_percent => {
            Verdict::NotBehind
        }
        _ => Verdict::Behind,
    }
}
