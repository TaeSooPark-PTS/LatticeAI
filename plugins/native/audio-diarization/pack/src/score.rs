//! RTTM files and the diarization error rate.

use std::collections::BTreeSet;

use lattice_pack_sdk::{PackError, PackResult};
use serde::Serialize;

/// Somebody speaks from `start` to `end`, in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Turn {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: String,
}

const STEP_MS: u64 = 10;
const MAX_MS: u64 = 24 * 3_600_000;
const MAX_SPEAKERS: usize = 64;

pub fn write(name: &str, turns: &[Turn]) -> String {
    let plain = |text: &str| text.split_whitespace().collect::<Vec<_>>().join("_");
    let line = |turn: &Turn| {
        format!(
            "SPEAKER {} 1 {:.3} {:.3} <NA> <NA> {} <NA> <NA>\n",
            plain(name),
            turn.start_ms as f64 / 1_000.0,
            (turn.end_ms - turn.start_ms) as f64 / 1_000.0,
            plain(&turn.speaker)
        )
    };
    turns.iter().map(line).collect()
}

pub fn read(text: &str, field: &str) -> PackResult<Vec<Turn>> {
    let mut turns = Vec::new();
    for (place, line) in text.lines().enumerate() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.first() != Some(&"SPEAKER") {
            continue;
        }
        let number = |at: usize| {
            let value = words.get(at)?.parse::<f64>().ok()?;
            let ms = value * 1_000.0;
            (0.0..=MAX_MS as f64)
                .contains(&ms)
                .then(|| ms.round() as u64)
        };
        let turn = number(3)
            .zip(number(4))
            .zip(words.get(7))
            .map(|((start, length), speaker)| Turn {
                start_ms: start,
                end_ms: start + length,
                speaker: (*speaker).into(),
            });
        turns.push(turn.ok_or_else(|| {
            PackError::invalid(format!("line {} is not a turn", place + 1)).at(field)
        })?);
    }
    Ok(turns)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Score {
    /// Share of the speech that is wrong. It can be more than 1.
    pub error_rate: f64,
    pub missed_ms: u64,
    pub false_alarm_ms: u64,
    pub confused_ms: u64,
    pub speech_ms: u64,
}

/// The pairing with the largest sum, as the column of every row.
fn pair(gains: &[Vec<i64>]) -> Vec<usize> {
    let size = gains.len();
    let (mut rows, mut columns) = (vec![0_i64; size + 1], vec![0_i64; size + 1]);
    let mut owner = vec![0_usize; size + 1];
    let mut way = vec![0_usize; size + 1];
    for row in 1..=size {
        owner[0] = row;
        let mut column = 0;
        let mut least = vec![i64::MAX; size + 1];
        let mut used = vec![false; size + 1];
        while owner[column] != 0 {
            used[column] = true;
            let (mut delta, mut next) = (i64::MAX, 0);
            for other in 1..=size {
                if used[other] {
                    continue;
                }
                let cost =
                    -gains[owner[column] - 1][other - 1] - rows[owner[column]] - columns[other];
                if cost < least[other] {
                    least[other] = cost;
                    way[other] = column;
                }
                if least[other] < delta {
                    delta = least[other];
                    next = other;
                }
            }
            for other in 0..=size {
                if used[other] {
                    rows[owner[other]] += delta;
                    columns[other] -= delta;
                } else if other > 0 {
                    least[other] -= delta;
                }
            }
            column = next;
        }
        while column != 0 {
            owner[column] = owner[way[column]];
            column = way[column];
        }
    }
    let mut pairs = vec![0; size];
    for column in 1..=size {
        pairs[owner[column] - 1] = column - 1;
    }
    pairs
}

/// Who speaks in every step of 10 ms.
fn steps(turns: &[Turn], names: &[&String], count: usize) -> Vec<u64> {
    let mut steps = vec![0_u64; count];
    for turn in turns {
        let Some(place) = names.iter().position(|name| **name == turn.speaker) else {
            continue;
        };
        let range =
            (turn.start_ms / STEP_MS) as usize..(turn.end_ms.div_ceil(STEP_MS) as usize).min(count);
        for step in &mut steps[range] {
            *step |= 1 << place;
        }
    }
    steps
}

/// Compares found turns with the true ones. Steps closer than `collar_ms` to a true border do not
/// count.
pub fn score(truth: &[Turn], found: &[Turn], collar_ms: u64) -> PackResult<Score> {
    let names = |turns: &'_ [Turn]| -> Vec<String> {
        let names: BTreeSet<&String> = turns.iter().map(|turn| &turn.speaker).collect();
        names.into_iter().cloned().collect()
    };
    let (true_names, found_names) = (names(truth), names(found));
    let size = true_names.len().max(found_names.len());
    if size > MAX_SPEAKERS {
        return Err(PackError::invalid(format!(
            "at most {MAX_SPEAKERS} speakers can be compared"
        )));
    }
    let end = truth
        .iter()
        .chain(found)
        .map(|turn| turn.end_ms)
        .max()
        .unwrap_or(0);
    let count = end.div_ceil(STEP_MS) as usize;
    let true_steps = steps(truth, &true_names.iter().collect::<Vec<_>>(), count);
    let found_steps = steps(found, &found_names.iter().collect::<Vec<_>>(), count);
    let mut counts = vec![true; count];
    for border in truth.iter().flat_map(|turn| [turn.start_ms, turn.end_ms]) {
        let from = (border.saturating_sub(collar_ms) / STEP_MS) as usize;
        let to = ((border + collar_ms) / STEP_MS) as usize;
        if collar_ms > 0 {
            counts[from.min(count)..to.min(count)].fill(false);
        }
    }
    let judged = || {
        let steps = true_steps.iter().zip(&found_steps).zip(&counts);
        steps
            .filter(|(_, counts)| **counts)
            .map(|((truth, found), _)| (*truth, *found))
    };
    let mut gains = vec![vec![0_i64; size]; size];
    for (truth, found) in judged() {
        for (row, gains) in gains
            .iter_mut()
            .enumerate()
            .filter(|(row, _)| truth >> row & 1 == 1)
        {
            debug_assert!(row < size);
            for (column, gain) in gains.iter_mut().enumerate() {
                *gain += (found >> column & 1) as i64;
            }
        }
    }
    let pairs = pair(&gains);
    let (mut missed, mut false_alarm, mut confused, mut speech) = (0, 0, 0, 0);
    for (truth, found) in judged() {
        let (true_count, found_count) =
            (u64::from(truth.count_ones()), u64::from(found.count_ones()));
        let right = pairs.iter().enumerate();
        let right =
            right.filter(|(row, column)| truth >> row & 1 == 1 && found >> **column & 1 == 1);
        speech += true_count;
        missed += true_count.saturating_sub(found_count);
        false_alarm += found_count.saturating_sub(true_count);
        confused += true_count.min(found_count) - right.count() as u64;
    }
    if speech == 0 {
        return Err(PackError::invalid(
            "the true turns have no speech to compare with",
        ));
    }
    Ok(Score {
        error_rate: (missed + false_alarm + confused) as f64 / speech as f64,
        missed_ms: missed * STEP_MS,
        false_alarm_ms: false_alarm * STEP_MS,
        confused_ms: confused * STEP_MS,
        speech_ms: speech * STEP_MS,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turns(list: &[(u64, u64, &str)]) -> Vec<Turn> {
        let turn = |(start, end, speaker): &(u64, u64, &str)| Turn {
            start_ms: *start,
            end_ms: *end,
            speaker: (*speaker).into(),
        };
        list.iter().map(turn).collect()
    }

    #[test]
    fn every_kind_of_error_counts() -> PackResult<()> {
        let truth = turns(&[
            (0, 4_000, "가"),
            (4_000, 8_000, "나"),
            (9_000, 11_000, "다"),
        ]);
        let same = turns(&[(0, 4_000, "2"), (4_000, 8_000, "1"), (9_000, 11_000, "0")]);
        assert_eq!(score(&truth, &same, 0)?.error_rate, 0.0);
        let found = turns(&[(0, 5_000, "x"), (5_000, 9_000, "y"), (9_000, 10_000, "z")]);
        let result = score(&truth, &found, 0)?;
        assert_eq!(
            (result.missed_ms, result.false_alarm_ms, result.confused_ms),
            (1_000, 1_000, 1_000)
        );
        assert!((result.error_rate - 0.3).abs() < 1e-9);
        assert_eq!(
            score(&truth, &turns(&[(0, 11_000, "x")]), 0)?.confused_ms,
            6_000
        );
        let near = turns(&[(100, 4_100, "x"), (4_100, 7_900, "y"), (9_000, 11_000, "z")]);
        assert!(score(&truth, &near, 0)?.error_rate > 0.0);
        assert_eq!(score(&truth, &near, 250)?.error_rate, 0.0);
        assert!(score(&[], &near, 0).is_err());
        Ok(())
    }

    #[test]
    fn files_keep_turns() -> PackResult<()> {
        let list = turns(&[(0, 1_500, "김_하나"), (1_500, 62_250, "B")]);
        assert_eq!(read(&write("회의 녹음.wav", &list), "/a")?, list);
        assert!(read("SPEAKER a 1 x 2 <NA> <NA> b", "/a").is_err());
        Ok(())
    }
}
