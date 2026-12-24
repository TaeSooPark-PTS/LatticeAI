//! Finds out what was deleted from a transcript, given only the text that is left.

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

use crate::transcript::Unit;

const MAX_CELLS: usize = 1 << 26;
const NEVER: u32 = u32::MAX / 2;

const JUMPED: u8 = 1;
const MATCHED_HERE: u8 = 2;

/// Units that stay, when `edited` is what is left of their text.
///
/// Spaces, punctuation and letter case do not matter. Among all ways to delete, it takes the one
/// with the fewest cuts, and it never cuts inside a unit.
pub fn kept_units(units: &[Unit], order: &[usize], edited: &str) -> PackResult<Vec<usize>> {
    struct Letter {
        value: char,
        place: usize,
        first: bool,
        last: bool,
    }
    let mut source: Vec<Letter> = Vec::new();
    for (place, &unit) in order.iter().enumerate() {
        let letters: Vec<char> = letters(&units[unit].text).collect();
        let count = letters.len();
        source.extend(letters.into_iter().enumerate().map(|(at, value)| Letter {
            value,
            place,
            first: at == 0,
            last: at + 1 == count,
        }));
    }
    let target: Vec<char> = letters(edited).collect();
    let unknown = || {
        PackError::invalid(
            "the edited text has words that were not said there, or only part of one; \
             text can be deleted but not added",
        )
    };
    if target.is_empty() {
        return Err(PackError::invalid("the edited text is empty"));
    }
    if target.len() > source.len() {
        return Err(unknown());
    }
    // WHY: letter i of the edited text can only match source letters i to i + slack.
    let slack = source.len() - target.len();
    let width = slack + 1;
    if target.len().saturating_mul(width) > MAX_CELLS {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            "too much changed at once; delete ranges instead",
        ));
    }
    let mut trace = vec![0_u8; target.len() * width];
    let mut matched = vec![NEVER; width];
    let mut best = vec![0_u32; width];
    for (row, letter) in target.iter().enumerate() {
        let mut next_matched = vec![NEVER; width];
        let mut next_best = vec![NEVER; width];
        let mut so_far = NEVER;
        for column in 0..width {
            let here = &source[row + column];
            let cell = &mut trace[row * width + column];
            if here.value == *letter {
                let along = if row == 0 { NEVER } else { matched[column] };
                let jump = if here.first { best[column] + 1 } else { NEVER };
                next_matched[column] = along.min(jump);
                if jump < along {
                    *cell |= JUMPED;
                }
            }
            let ends = if here.last {
                next_matched[column]
            } else {
                NEVER
            };
            if ends < so_far {
                so_far = ends;
                *cell |= MATCHED_HERE;
            }
            next_best[column] = so_far;
        }
        matched = next_matched;
        best = next_best;
    }
    if best[slack] >= NEVER {
        return Err(unknown());
    }
    let mut kept = vec![false; order.len()];
    let mut column = slack;
    let mut inside = false;
    for row in (0..target.len()).rev() {
        if !inside {
            while trace[row * width + column] & MATCHED_HERE == 0 {
                column -= 1;
            }
        }
        kept[source[row + column].place] = true;
        inside = trace[row * width + column] & JUMPED == 0;
    }
    let silent = |place: usize| letters(&units[order[place]].text).next().is_none();
    Ok((0..order.len())
        .filter(|&place| kept[place] || (silent(place) && place > 0 && kept[place - 1]))
        .map(|place| order[place])
        .collect())
}

fn letters(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .filter(|letter| letter.is_alphanumeric())
        .flat_map(char::to_lowercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<Unit> {
        text.split(' ')
            .enumerate()
            .map(|(number, word)| Unit {
                segment: 0,
                start: number as u64,
                end: number as u64 + 1,
                text: word.into(),
                is_word: true,
            })
            .collect()
    }

    fn kept(source: &str, edited: &str) -> PackResult<Vec<usize>> {
        let units = units(source);
        let order: Vec<usize> = (0..units.len()).collect();
        kept_units(&units, &order, edited)
    }

    #[test]
    fn finds_the_deletion_with_the_fewest_cuts() -> PackResult<()> {
        let source = "We went, um, we went to the the store.";
        assert_eq!(kept(source, "We went to the store")?, [3, 4, 5, 7, 8]);
        assert_eq!(
            kept(source, "we went to the the store")?,
            [3, 4, 5, 6, 7, 8]
        );
        assert_eq!(
            kept("오늘은 어 회의를 음 시작합니다", "오늘은 회의를 시작합니다")?,
            [0, 2, 4]
        );
        assert_eq!(kept("a b c", "A, B; C!")?, [0, 1, 2]);
        Ok(())
    }

    #[test]
    fn refuses_added_and_half_words() {
        for (source, edited) in [
            ("one two three", "one four"),
            ("one two three", "three one"),
            ("another day", "other day"),
            ("one", "one one"),
            ("one", "..."),
        ] {
            let error = kept(source, edited).err();
            assert_eq!(
                error.map(|error| error.code),
                Some(ErrorCode::InvalidInput),
                "{edited}"
            );
        }
    }
}
