//! Reads a table twice, and a third time or more for exact keys.

use lattice_pack_sdk::{PackError, PackResult};

use crate::column::{mix, Against, First, Second};
use crate::keys::{repeats, Repeats};
use crate::number::Kind;
use crate::sketch::distinct::Distinct;
use crate::table::{Stage, Table};

/// Memory for exact counts of different values, over all columns.
const EXACT: usize = 64 * 1024 * 1024;
/// Most columns of one profile.
const MOST_COLUMNS: usize = 2_000;
/// Columns with keys that are checked exactly.
const MOST_KEYS: usize = 64;

pub struct Column {
    pub first: First,
    pub second: Second,
    /// Exact, for columns that could be a key.
    pub repeats: Option<Repeats>,
}

impl Column {
    /// Different values, and whether the number is exact.
    pub fn distinct(&self, rows: u64) -> Option<(u64, bool)> {
        let counted = self.first.distinct.as_ref().map(Distinct::count);
        match &self.repeats {
            Some(repeats) => Some((self.first.present(rows) - repeats.again, true)),
            None => counted,
        }
    }
}

pub struct Measured {
    pub rows: u64,
    pub columns: Vec<Column>,
    /// Rows that equal an earlier one. Nothing when some columns cannot be compared.
    pub repeated_rows: Option<Repeats>,
}

/// Finds out which counts an earlier profile needs, once the first reading is done.
pub type Asked<'a> = &'a mut dyn FnMut(u64, &[First]) -> Vec<Against>;

/// The positions of columns by name, or of all.
pub fn positions(table: &Table<'_>, names: &[String]) -> PackResult<Vec<usize>> {
    let schema = table.schema();
    if names.is_empty() {
        return Ok((0..schema.fields().len()).collect());
    }
    let mut found = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let position = data_parquet::schema::position(schema, name)
            .map_err(|error| error.at(format!("/columns/{index}")))?;
        if !found.contains(&position) {
            found.push(position);
        }
    }
    Ok(found)
}

pub fn measure(
    table: &Table<'_>,
    columns: &[usize],
    bars: usize,
    stage: Stage,
    asked: Asked<'_>,
) -> PackResult<Measured> {
    if columns.len() > MOST_COLUMNS {
        return Err(PackError::invalid(format!(
            "`{}` has {} columns; choose at most {MOST_COLUMNS}",
            table.name,
            columns.len()
        ))
        .at("/columns"));
    }
    let schema = table.schema();
    let most_exact = (EXACT / 16 / columns.len().max(1)).clamp(1_024, 65_536);
    let mut firsts: Vec<First> = columns
        .iter()
        .map(|index| {
            let field = schema.field(*index);
            First::new(
                field.name(),
                field.data_type(),
                field.is_nullable(),
                most_exact,
            )
        })
        .collect();
    let comparable = !firsts.is_empty() && firsts.iter().all(|first| first.distinct.is_some());
    let mut prints = Distinct::new(65_536);
    let mut row_prints: Vec<u128> = Vec::new();
    let rows = table.read(columns, stage.part(0, 3), &mut |before, arrays| {
        row_prints.clear();
        row_prints.resize(arrays.first().map_or(0, |array| array.len()), 0);
        for (first, array) in firsts.iter_mut().zip(arrays) {
            first.add(before, array, &mut row_prints)?;
        }
        if comparable {
            row_prints.iter().for_each(|print| prints.add(*print));
        }
        Ok(())
    })?;

    let against = asked(rows, &firsts);
    let mut seconds: Vec<Second> = firsts
        .iter()
        .zip(
            against
                .into_iter()
                .chain(std::iter::repeat_with(Against::default)),
        )
        .map(|(first, against)| Second::new(first, bars, against))
        .collect();
    table.read(columns, stage.part(1, 3), &mut |before, arrays| {
        for ((second, first), array) in seconds.iter_mut().zip(&firsts).zip(arrays) {
            second.add(before, array, first)?;
        }
        Ok(())
    })?;

    let (mut found, repeated_rows) = exact_keys(
        table,
        columns,
        rows,
        &firsts,
        comparable.then_some(&prints),
        stage.part(2, 3),
    )?;
    let columns = firsts
        .into_iter()
        .zip(seconds)
        .enumerate()
        .map(|(index, (first, second))| Column {
            first,
            second,
            repeats: found.get_mut(index).and_then(Option::take),
        })
        .collect();
    Ok(Measured {
        rows,
        columns,
        repeated_rows,
    })
}

/// Checks columns that could be a key exactly, and whole rows too.
fn exact_keys(
    table: &Table<'_>,
    columns: &[usize],
    rows: u64,
    firsts: &[First],
    prints: Option<&Distinct>,
    stage: Stage,
) -> PackResult<(Vec<Option<Repeats>>, Option<Repeats>)> {
    let candidates: Vec<usize> = firsts
        .iter()
        .enumerate()
        .filter(|(_, first)| {
            let distinct = first
                .distinct
                .as_ref()
                .map_or(0, |distinct| distinct.count().0);
            let present = first.present(rows);
            // WHY: that no two measurements are the same says nothing about them.
            let key = !matches!(first.kind, Kind::Real | Kind::Time);
            key && present > 1 && distinct as f64 >= 0.9 * present as f64
        })
        .map(|(index, _)| index)
        .take(MOST_KEYS)
        .collect();
    let singles: Vec<[usize; 1]> = candidates.iter().map(|index| [columns[*index]]).collect();
    let mut keys: Vec<&[usize]> = singles.iter().map(<[usize; 1]>::as_slice).collect();
    let mut found = vec![None; firsts.len()];
    // WHY: the keys come first, since no row repeats when one of its columns never does.
    let mut answers = if keys.is_empty() {
        Vec::new()
    } else {
        repeats(table, rows, &keys, stage.part(0, 2))?
    };
    let has_key = candidates
        .iter()
        .zip(&answers)
        .any(|(index, answer)| answer.again == 0 && firsts[*index].missing == 0);
    for (index, answer) in candidates.iter().zip(answers.drain(..)) {
        found[*index] = Some(answer);
    }
    let whole = match prints.map(Distinct::count) {
        None => None,
        Some(_) if has_key => Some(Repeats::default()),
        Some((count, true)) if count == rows => Some(Repeats::default()),
        Some(_) => {
            keys = vec![columns];
            crate::keys::repeated_rows(table, rows, keys[0], stage.part(1, 2)).map(Some)?
        }
    };
    Ok((found, whole))
}

/// The start of every print of a row.
pub fn print_of(hashes: impl Iterator<Item = Option<u128>>) -> u128 {
    hashes.fold(0, mix)
}
