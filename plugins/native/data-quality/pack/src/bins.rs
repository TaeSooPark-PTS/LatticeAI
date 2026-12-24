//! Where the bars of a histogram begin and end.

use crate::number::Kind;

const SECOND: f64 = 1_000.0;
const DAY: f64 = 86_400.0 * SECOND;

/// Lengths of time that people count in, in milliseconds, up to a week.
const SPANS: [f64; 17] = [
    1.0,
    10.0,
    100.0,
    SECOND,
    5.0 * SECOND,
    15.0 * SECOND,
    60.0 * SECOND,
    300.0 * SECOND,
    900.0 * SECOND,
    3_600.0 * SECOND,
    3.0 * 3_600.0 * SECOND,
    6.0 * 3_600.0 * SECOND,
    12.0 * 3_600.0 * SECOND,
    DAY,
    2.0 * DAY,
    7.0 * DAY,
    14.0 * DAY,
];

/// Lengths of time in months.
const MONTHS: [i64; 9] = [1, 3, 6, 12, 24, 60, 120, 600, 1_200];

/// Edges of at most `most` bars from `low` to `high`. A bar holds its lower edge but not its upper
/// one, except for the last bar, which holds both.
pub fn edges(kind: Kind, low: f64, high: f64, most: usize) -> Vec<f64> {
    if !(low.is_finite() && high.is_finite()) || low > high {
        return Vec::new();
    }
    let most = most.max(1) as f64;
    match kind {
        Kind::Time => times(low, high, most),
        Kind::Whole if high - low + 1.0 <= most => (0..=(high - low) as u32 + 1)
            .map(|step| low + f64::from(step))
            .collect(),
        _ if low == high => vec![low, high],
        kind => steps(
            low,
            high,
            tidy((high - low) / most, kind == Kind::Whole),
            most,
        ),
    }
}

/// The next of 1, 2, 2.5 and 5 times a power of ten.
fn tidy(width: f64, whole: bool) -> f64 {
    let power = 10_f64.powf(width.log10().floor());
    let width = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|step| step * power)
        .find(|step| *step >= width * (1.0 - 1e-9) && (!whole || step.fract() == 0.0))
        .unwrap_or(10.0 * power);
    if whole {
        width.max(1.0)
    } else {
        width
    }
}

fn steps(low: f64, high: f64, width: f64, most: f64) -> Vec<f64> {
    let first = (low / width).floor();
    let count = ((high / width).floor() - first) as i64 + 1;
    // WHY: tidy edges can need one bar more than there may be, and very close values none at all.
    if count as f64 > most + 1.0 || width <= 0.0 || !width.is_finite() {
        return vec![low, high];
    }
    let edges: Vec<f64> = (0..=count)
        .map(|step| {
            let edge = (first + step as f64) * width;
            format!("{edge:.12e}").parse().unwrap_or(edge)
        })
        .collect();
    let apart = edges.windows(2).all(|pair| pair[0] < pair[1]);
    let around = edges.first().is_some_and(|edge| *edge <= low)
        && edges.last().is_some_and(|edge| *edge >= high);
    if apart && around {
        edges
    } else {
        vec![low, high]
    }
}

fn times(low: f64, high: f64, most: f64) -> Vec<f64> {
    if low == high {
        return vec![low, high];
    }
    let width = (high - low) / most;
    if let Some(span) = SPANS.into_iter().find(|span| *span >= width) {
        // WHY: 1970 began on a Thursday, and weeks are counted from Monday.
        let shift = if span % (7.0 * DAY) == 0.0 {
            4.0 * DAY
        } else {
            0.0
        };
        let edges = steps(low - shift, high - shift, span, most);
        return edges.into_iter().map(|edge| edge + shift).collect();
    }
    let (from, to) = (month(low), month(high));
    let span = MONTHS
        .into_iter()
        .find(|span| (to - from) as f64 / *span as f64 <= most)
        .unwrap_or(12_000);
    let first = from.div_euclid(span);
    let last = to.div_euclid(span) + 1;
    (first..=last).map(|step| start_of(step * span)).collect()
}

/// Months since the year 0 of a time in milliseconds since 1970.
fn month(time: f64) -> i64 {
    let days = (time / DAY).floor() as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let rest = day - (365 * year + year / 4 - year / 100);
    let shifted = (5 * rest + 2) / 153;
    (era * 400 + year) * 12 + shifted + 2
}

/// The first moment of a month that [`month`] counts.
fn start_of(month: i64) -> f64 {
    let (year, month) = (month.div_euclid(12), month.rem_euclid(12));
    let (year, shifted) = if month < 2 {
        (year - 1, month + 10)
    } else {
        (year, month - 2)
    };
    let era = year.div_euclid(400);
    let year = year.rem_euclid(400);
    let day = (153 * shifted + 2) / 5 + 365 * year + year / 4 - year / 100;
    (era * 146_097 + day - 719_468) as f64 * DAY
}

/// The bar that a value is in. Values outside have none.
pub fn bar(edges: &[f64], value: f64) -> Option<usize> {
    let last = edges.len().checked_sub(2)?;
    if value < edges[0] || value > edges[last + 1] {
        return None;
    }
    Some(
        edges
            .partition_point(|edge| *edge <= value)
            .saturating_sub(1)
            .min(last),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_are_tidy() {
        assert_eq!(edges(Kind::Whole, 1.0, 4.0, 20), [1.0, 2.0, 3.0, 4.0, 5.0]);
        assert_eq!(
            edges(Kind::Real, 0.03, 0.98, 5),
            [0.0, 0.2, 0.4, 0.6, 0.8, 1.0]
        );
        assert_eq!(edges(Kind::Whole, 3.0, 97.0, 10).len(), 11);
        assert_eq!(edges(Kind::Real, 5.0, 5.0, 10), [5.0, 5.0]);
        assert!(edges(Kind::Real, f64::NEG_INFINITY, 5.0, 10).is_empty());
        for (low, high) in [
            (1e-300, 2e-300),
            (1.0, 1.0 + 1e-15),
            (-1e300, 1e300),
            (-7.3, 1e9),
        ] {
            let edges = edges(Kind::Real, low, high, 20);
            assert!(edges.len() <= 22, "{edges:?}");
            assert!(
                edges[0] <= low && edges[edges.len() - 1] >= high,
                "{edges:?}"
            );
        }
    }

    #[test]
    fn months_begin_on_the_first() {
        let day = |days: i64| days as f64 * DAY;
        assert_eq!((month(0.0), start_of(month(0.0))), (1_970 * 12, 0.0));
        for days in (-800_000..800_000).step_by(17) {
            let month = month(day(days));
            assert!(start_of(month) <= day(days) && start_of(month + 1) > day(days));
        }
        let year = edges(Kind::Time, day(19_723), day(19_723 + 365), 12);
        assert_eq!(year.len(), 13);
        assert_eq!(year[1], day(19_723 + 31));
        let weeks = edges(Kind::Time, day(19_723), day(19_723 + 60), 10);
        assert_eq!((weeks[0], weeks[1]), (day(19_723), day(19_730)));
    }

    #[test]
    fn values_find_their_bar() {
        let edges = [0.0, 1.0, 2.0];
        let bars = [-0.1, 0.0, 0.9, 1.0, 2.0, 2.1].map(|value| bar(&edges, value));
        assert_eq!(bars, [None, Some(0), Some(0), Some(1), Some(1), None]);
        assert_eq!(bar(&[5.0, 5.0], 5.0), Some(0));
        assert_eq!(bar(&[], 5.0), None);
    }
}
