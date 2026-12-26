//! How well stated probabilities match what happened. Whole numbers only, so that the same
//! judgements always give the same result on every computer.

use serde::{Deserialize, Serialize};

/// Below this number of judgements nothing is said about a person's confidence.
pub const ENOUGH: usize = 10;
const BIN_STARTS: [u8; 5] = [0, 20, 40, 60, 80];

/// A stated chance in percent and whether the expected thing happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judgement {
    pub probability: u8,
    pub came_true: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    NotEnough,
    Fitting,
    Overconfident,
    Underconfident,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Leaning {
    NotEnough,
    Even,
    TooHopeful,
    TooCautious,
}

/// One point of the calibration curve. Percentages have one decimal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bin {
    pub from: u8,
    pub to: u8,
    pub count: usize,
    pub stated: String,
    pub happened: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Calibration {
    pub count: usize,
    pub needed: usize,
    /// 0 is perfect, 0.25 is what saying 50 % every time gives, 1 is always wrong.
    pub brier: Option<String>,
    /// The score of someone who knows only how often such things happen.
    pub reference_brier: Option<String>,
    pub stated: Option<String>,
    pub happened: Option<String>,
    /// How sure the person was, whichever way, and how often that side was right.
    pub sureness: Option<String>,
    pub right: Option<String>,
    pub confidence: Confidence,
    pub leaning: Leaning,
    /// Only the parts of the scale that were used.
    pub curve: Vec<Bin>,
}

/// `top / bottom` with a fixed number of decimals, half away from zero.
fn ratio(top: i128, bottom: i128, decimals: u32) -> String {
    let scale = 10_i128.pow(decimals);
    let doubled = top.abs() * scale * 2 + bottom;
    let value = doubled / (bottom * 2);
    let sign = if top < 0 && value > 0 { "-" } else { "" };
    if decimals == 0 {
        return format!("{sign}{value}");
    }
    let width = decimals as usize;
    format!("{sign}{}.{:0width$}", value / scale, value % scale)
}

/// Whether a gap is larger than chance explains, at about one in ten for honest probabilities.
///
/// `gap` is the summed difference in percent points and `spread` the summed `p * (100 - p)`.
fn beyond_chance(gap: i128, spread: i128) -> bool {
    gap * gap * 100 > spread * 271
}

fn curve(judgements: &[Judgement]) -> Vec<Bin> {
    BIN_STARTS
        .iter()
        .filter_map(|&from| {
            let to = if from == 80 { 100 } else { from + 19 };
            let inside: Vec<&Judgement> = judgements
                .iter()
                .filter(|j| (from..=to).contains(&j.probability))
                .collect();
            let count = inside.len() as i128;
            let stated: i128 = inside.iter().map(|j| i128::from(j.probability)).sum();
            let happened = inside.iter().filter(|j| j.came_true).count() as i128;
            (count > 0).then(|| Bin {
                from,
                to,
                count: inside.len(),
                stated: ratio(stated, count, 1),
                happened: ratio(happened * 100, count, 1),
            })
        })
        .collect()
}

pub fn calibrate(judgements: &[Judgement]) -> Calibration {
    let n = judgements.len() as i128;
    let mut squares = 0;
    let (mut stated, mut happened, mut sure, mut right_twice, mut spread) = (0, 0, 0, 0, 0);
    for judgement in judgements {
        let p = i128::from(judgement.probability.min(100));
        let outcome = if judgement.came_true { 100 } else { 0 };
        squares += (p - outcome) * (p - outcome);
        stated += p;
        happened += outcome;
        sure += p.max(100 - p);
        // WHY: at 50 % neither side was chosen, so it is half right whatever happens.
        right_twice += match p.cmp(&50) {
            std::cmp::Ordering::Equal => 1,
            side => 2 * i128::from(side.is_gt() == judgement.came_true),
        };
        spread += p * (100 - p);
    }
    let right = right_twice * 50;
    let enough = judgements.len() >= ENOUGH;
    let (confidence, leaning) = if !enough {
        (Confidence::NotEnough, Leaning::NotEnough)
    } else {
        let confidence = match sure - right {
            gap if !beyond_chance(gap, spread) => Confidence::Fitting,
            gap if gap > 0 => Confidence::Overconfident,
            _ => Confidence::Underconfident,
        };
        let leaning = match stated - happened {
            gap if !beyond_chance(gap, spread) => Leaning::Even,
            gap if gap > 0 => Leaning::TooHopeful,
            _ => Leaning::TooCautious,
        };
        (confidence, leaning)
    };
    let some = |text: String| (n > 0).then_some(text);
    let n1 = n.max(1);
    Calibration {
        count: judgements.len(),
        needed: ENOUGH,
        brier: some(ratio(squares, n1 * 10_000, 4)),
        reference_brier: some(ratio(happened * (100 * n1 - happened), n1 * n1 * 10_000, 4)),
        stated: some(ratio(stated, n1, 1)),
        happened: some(ratio(happened, n1, 1)),
        sureness: some(ratio(sure, n1, 1)),
        right: some(ratio(right, n1, 1)),
        confidence,
        leaning,
        curve: curve(judgements),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn judged(probability: u8, hits: usize, misses: usize) -> Vec<Judgement> {
        let one = |came_true| Judgement {
            probability,
            came_true,
        };
        let mut all = vec![one(true); hits];
        all.extend(vec![one(false); misses]);
        all
    }

    #[test]
    fn the_brier_score_matches_a_hand_calculation() {
        let mut judgements = judged(70, 1, 0);
        judgements.extend(judged(20, 0, 1));
        judgements.extend(judged(90, 0, 1));
        let result = calibrate(&judgements);
        assert_eq!(result.brier.as_deref(), Some("0.3133"));
        assert_eq!(result.reference_brier.as_deref(), Some("0.2222"));
        assert_eq!(result.stated.as_deref(), Some("60.0"));
        assert_eq!(result.happened.as_deref(), Some("33.3"));
        assert_eq!(result.confidence, Confidence::NotEnough);
    }

    #[test]
    fn being_sure_and_wrong_is_overconfident_whichever_way_it_was_said() {
        assert_eq!(
            calibrate(&judged(90, 5, 5)).confidence,
            Confidence::Overconfident
        );
        let doubters = calibrate(&judged(10, 5, 5));
        assert_eq!(doubters.confidence, Confidence::Overconfident);
        assert_eq!(doubters.leaning, Leaning::TooCautious);
        assert_eq!(calibrate(&judged(90, 5, 5)).leaning, Leaning::TooHopeful);
    }

    #[test]
    fn always_right_at_low_confidence_is_underconfident() {
        assert_eq!(
            calibrate(&judged(60, 12, 0)).confidence,
            Confidence::Underconfident
        );
        let fair = calibrate(&judged(70, 7, 3));
        assert_eq!(fair.confidence, Confidence::Fitting);
        assert_eq!(fair.leaning, Leaning::Even);
        let coin = calibrate(&judged(50, 9, 3));
        assert_eq!(coin.right.as_deref(), Some("50.0"));
        assert_eq!(coin.confidence, Confidence::Fitting);
    }

    #[test]
    fn certainty_leaves_no_room_for_chance() {
        let result = calibrate(&judged(100, 9, 1));
        assert_eq!(result.confidence, Confidence::Overconfident);
        assert_eq!(
            calibrate(&judged(100, 10, 0)).confidence,
            Confidence::Fitting
        );
    }

    #[test]
    fn the_curve_covers_every_probability_once_and_order_does_not_matter() {
        let mut all: Vec<Judgement> = (0..=100)
            .map(|probability| Judgement {
                probability,
                came_true: probability % 3 == 0,
            })
            .collect();
        let result = calibrate(&all);
        assert_eq!(result.curve.iter().map(|bin| bin.count).sum::<usize>(), 101);
        assert_eq!(result.curve[4].stated, "90.0");
        all.reverse();
        assert_eq!(calibrate(&all), result);
    }

    #[test]
    fn no_judgements_give_no_numbers() {
        let result = calibrate(&[]);
        assert_eq!((result.count, result.brier), (0, None));
        assert!(result.curve.is_empty());
    }
}
