//! Exact answers about keys: which are used twice, and which have no partner in another table.
//!
//! Keys are kept as hashes of 128 bits in sorted lists. When they do not fit, the table is read
//! several times, each time for the hashes of one part of the range, so that the memory stays the
//! same however long the table is.

use data_parquet::fail;
use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

use crate::hash::{hashes, join};
use crate::measure::print_of;
use crate::table::{Stage, Table};
use crate::text::EXAMPLES;

/// Hashes in memory at a time, 160 MiB.
const ROOM: usize = 10 * 1024 * 1024;
/// Most readings of one table. With this many, two billion rows can be checked.
const READINGS: usize = 200;

/// What is known about the values of a key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repeats {
    /// Rows whose key an earlier row already has.
    pub again: u64,
    /// Rows whose key more than one row has, the first ones included.
    pub rows: u64,
    /// The first rows of some repeated keys, counted from 1.
    pub examples: Vec<u64>,
}

/// One part of the work: a key, and the hashes of it that one reading looks at.
#[derive(Debug, Clone, Copy)]
struct Unit {
    key: usize,
    part: usize,
    parts: usize,
}

impl Unit {
    fn holds(self, hash: u128) -> bool {
        ((hash >> 96) as u64 * self.parts as u64) >> 32 == self.part as u64
    }
}

/// Joins the hashes of the columns of a key. A row where one of them is missing has no key,
/// unless missing values count like any other.
fn combined(columns: &[Vec<Option<u128>>], row: usize, missing_counts: bool) -> Option<u128> {
    match columns {
        columns if missing_counts => Some(print_of(columns.iter().map(|column| column[row]))),
        [column] => column[row],
        columns => {
            let parts: Option<Vec<u128>> = columns.iter().map(|column| column[row]).collect();
            parts.map(|parts| join(parts.into_iter()))
        }
    }
}

/// Reads the keys of a table. `each` gets the position of the key, the row and the hash.
fn read_keys(
    table: &Table<'_>,
    keys: &[&[usize]],
    missing_counts: bool,
    stage: Stage,
    each: &mut dyn FnMut(usize, u64, Option<u128>) -> PackResult<()>,
) -> PackResult<()> {
    let mut columns: Vec<usize> = keys.iter().flat_map(|key| key.iter().copied()).collect();
    columns.sort_unstable();
    columns.dedup();
    table.read(&columns, stage, &mut |first, arrays| {
        let all = arrays
            .iter()
            .map(|array| hashes(array).map_err(|error| fail(&table.name, &error)))
            .collect::<PackResult<Vec<_>>>()?;
        for (position, key) in keys.iter().enumerate() {
            let parts: Vec<Vec<Option<u128>>> = key
                .iter()
                .filter_map(|column| columns.binary_search(column).ok())
                .map(|index| all[index].clone())
                .collect();
            for row in 0..arrays.first().map_or(0, |array| array.len()) {
                each(
                    position,
                    first + row as u64 + 1,
                    combined(&parts, row, missing_counts),
                )?;
            }
        }
        Ok(())
    })?;
    Ok(())
}

fn too_long(table: &Table<'_>) -> PackError {
    PackError::new(
        ErrorCode::LimitExceeded,
        format!(
            "`{}` has too many rows for an exact check of its keys",
            table.name
        ),
    )
}

/// Counts repeated keys. Rows without a key do not count.
pub fn repeats(
    table: &Table<'_>,
    rows: u64,
    keys: &[&[usize]],
    stage: Stage,
) -> PackResult<Vec<Repeats>> {
    count(table, rows, keys, false, stage)
}

/// Counts rows that repeat in these columns, where a missing value equals another one.
pub fn repeated_rows(
    table: &Table<'_>,
    rows: u64,
    columns: &[usize],
    stage: Stage,
) -> PackResult<Repeats> {
    let found = count(table, rows, &[columns], true, stage)?;
    Ok(found.into_iter().next().unwrap_or_default())
}

fn count(
    table: &Table<'_>,
    rows: u64,
    keys: &[&[usize]],
    missing_counts: bool,
    stage: Stage,
) -> PackResult<Vec<Repeats>> {
    let parts = (rows as usize).div_ceil(ROOM).max(1);
    let together = (ROOM / (rows as usize).div_ceil(parts).max(1)).max(1);
    let units: Vec<Unit> = (0..keys.len())
        .flat_map(|key| (0..parts).map(move |part| Unit { key, part, parts }))
        .collect();
    let readings: Vec<&[Unit]> = units.chunks(together).collect();
    if readings.len() > READINGS {
        return Err(too_long(table));
    }
    let mut found = vec![Repeats::default(); keys.len()];
    let mut wanted: Vec<Vec<u128>> = vec![Vec::new(); keys.len()];
    for (index, units) in readings.iter().enumerate() {
        let stage = stage.part(index, readings.len() + 1);
        let used: Vec<&[usize]> = units.iter().map(|unit| keys[unit.key]).collect();
        let mut seen: Vec<Vec<u128>> = vec![Vec::new(); units.len()];
        read_keys(
            table,
            &used,
            missing_counts,
            stage,
            &mut |place, _, hash| {
                if let Some(hash) = hash.filter(|hash| units[place].holds(*hash)) {
                    seen[place].push(hash);
                }
                Ok(())
            },
        )?;
        for (unit, mut seen) in units.iter().zip(seen) {
            seen.sort_unstable();
            for same in seen.chunk_by(|a, b| a == b).filter(|same| same.len() > 1) {
                found[unit.key].again += same.len() as u64 - 1;
                found[unit.key].rows += same.len() as u64;
                if wanted[unit.key].len() < EXAMPLES {
                    wanted[unit.key].push(same[0]);
                }
            }
        }
    }
    let with: Vec<usize> = (0..keys.len())
        .filter(|key| !wanted[*key].is_empty())
        .collect();
    if !with.is_empty() {
        let used: Vec<&[usize]> = with.iter().map(|key| keys[*key]).collect();
        let stage = stage.part(readings.len(), readings.len() + 1);
        read_keys(
            table,
            &used,
            missing_counts,
            stage,
            &mut |place, row, hash| {
                let key = with[place];
                // WHY: two rows of each value show the pair.
                if hash.is_some_and(|hash| wanted[key].contains(&hash))
                    && found[key].examples.len() < 2 * EXAMPLES
                {
                    found[key].examples.push(row);
                }
                Ok(())
            },
        )?;
    }
    Ok(found)
}

/// Rows of one table whose key is not in another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Strays {
    pub rows: u64,
    pub examples: Vec<u64>,
}

/// Finds rows of `table` whose key no row of `other` has. Rows without a key do not count.
pub fn strays(
    (table, key): (&Table<'_>, &[usize]),
    (other, partner, others): (&Table<'_>, &[usize], u64),
    stage: Stage,
) -> PackResult<Strays> {
    let parts = (others as usize).div_ceil(ROOM).max(1);
    if parts > READINGS {
        return Err(too_long(other));
    }
    let mut found = Strays::default();
    for part in 0..parts {
        let unit = Unit {
            key: 0,
            part,
            parts,
        };
        let mut known: Vec<u128> = Vec::new();
        read_keys(
            other,
            &[partner],
            false,
            stage.part(2 * part, 2 * parts),
            &mut |_, _, hash| {
                known.extend(hash.filter(|hash| unit.holds(*hash)));
                Ok(())
            },
        )?;
        known.sort_unstable();
        read_keys(
            table,
            &[key],
            false,
            stage.part(2 * part + 1, 2 * parts),
            &mut |_, row, hash| {
                if hash.is_some_and(|hash| unit.holds(hash) && known.binary_search(&hash).is_err())
                {
                    found.rows += 1;
                    if found.examples.len() < EXAMPLES {
                        found.examples.push(row);
                    }
                }
                Ok(())
            },
        )?;
    }
    found.examples.sort_unstable();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::text;

    #[test]
    fn every_hash_is_in_exactly_one_part() {
        for parts in [1, 2, 3, 200] {
            for value in 0..2_000 {
                let hash = text(&value.to_string());
                let held = (0..parts).filter(|part| {
                    Unit {
                        key: 0,
                        part: *part,
                        parts,
                    }
                    .holds(hash)
                });
                assert_eq!(held.count(), 1);
            }
        }
    }
}
