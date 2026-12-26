//! What is kept of a table to compare a later one with it.
//!
//! A snapshot has counts and no rows. Values themselves are only in it for columns with a few
//! of them, such as a status or a region, where a new value matters.

use lattice_pack_sdk::{Host, PackError, PackResult, StoreOp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::column::First;
use crate::measure::{Column, Measured};
use crate::number::Kind;
use crate::table::Table;

/// Version of the format.
const FORMAT: u32 = 1;
/// Most values of a column that are kept.
const MOST_VALUES: usize = 60;
/// Share of the rows from which a value is kept although not all fit.
const LEAST_SHARE: f64 = 0.01;
/// Snapshots of one name that are kept.
const MOST_KEPT: usize = 50;
/// Entries that are fetched from the store at a time.
const PAGE: u32 = 100;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub format: u32,
    pub file: String,
    pub sha256: String,
    pub taken_ms: u64,
    pub rows: u64,
    pub repeated_rows: Option<u64>,
    pub columns: Vec<Shape>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Shape {
    pub name: String,
    #[serde(rename = "type")]
    pub data_type: String,
    pub nullable: bool,
    pub kind: Kind,
    pub missing: u64,
    pub distinct: Option<u64>,
    pub unique: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread: Option<Spread>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Values>,
}

/// How many numbers are at or below each edge and above the one before; the last count is for
/// what is above all edges.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Spread {
    pub smallest: f64,
    pub largest: f64,
    pub smallest_shown: Value,
    pub largest_shown: Value,
    pub edges: Vec<f64>,
    pub counts: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Values {
    /// True when the column had no others.
    pub whole: bool,
    pub list: Vec<Counted>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Counted {
    /// The hash in hexadecimal digits.
    pub hash: String,
    pub value: Value,
    pub count: u64,
}

impl Counted {
    pub fn hash(&self) -> u128 {
        u128::from_str_radix(&self.hash, 16).unwrap_or_default()
    }
}

impl Shape {
    fn of(column: &Column, rows: u64) -> PackResult<Self> {
        let (first, second) = (&column.first, &column.second);
        let distinct = column.distinct(rows);
        let spread = first
            .numbers
            .as_ref()
            .and_then(|numbers| Some((numbers.smallest?, numbers.largest?)))
            .map(|(smallest, largest)| {
                let shown = |value| crate::number::shown(value, &first.data_type);
                Ok::<_, PackError>(Spread {
                    smallest,
                    largest,
                    smallest_shown: shown(smallest)?,
                    largest_shown: shown(largest)?,
                    edges: second.cuts.clone(),
                    counts: second.cut_counts.clone(),
                })
            })
            .transpose()?;
        Ok(Self {
            name: first.name.clone(),
            data_type: data_parquet::value::type_name(&first.data_type),
            nullable: first.nullable,
            kind: first.kind,
            missing: first.missing,
            distinct: distinct.map(|(count, _)| count),
            unique: unique(column, rows),
            spread,
            values: values(column, rows),
        })
    }
}

/// Whether no value is there twice, when this is known for sure.
pub fn unique(column: &Column, rows: u64) -> Option<bool> {
    let present = column.first.present(rows);
    match column.distinct(rows) {
        Some((count, true)) if present > 0 => Some(count == present),
        Some((count, false)) if (count as f64) < 0.8 * present as f64 => Some(false),
        _ => None,
    }
}

fn values(column: &Column, rows: u64) -> Option<Values> {
    let few = matches!(column.first.kind, Kind::Text | Kind::Whole | Kind::Flag);
    let present = column.first.present(rows);
    if !few || present == 0 || unique(column, rows) == Some(true) && present > 20 {
        return None;
    }
    let top = column.second.top();
    let whole = column.second.whole && top.len() <= MOST_VALUES;
    let list: Vec<Counted> = top
        .into_iter()
        .take(MOST_VALUES)
        .filter(|(_, common)| whole || common.count as f64 >= LEAST_SHARE * present as f64)
        .map(|(hash, common)| Counted {
            hash: format!("{hash:032x}"),
            value: common.value.clone(),
            count: common.count,
        })
        .collect();
    (!list.is_empty()).then_some(Values { whole, list })
}

impl Snapshot {
    pub fn of(table: &Table<'_>, measured: &Measured, taken_ms: u64) -> PackResult<Self> {
        let origin = table.origin();
        Ok(Self {
            format: FORMAT,
            file: origin.file,
            sha256: origin.sha256,
            taken_ms,
            rows: measured.rows,
            repeated_rows: measured.repeated_rows.as_ref().map(|repeats| repeats.again),
            columns: measured
                .columns
                .iter()
                .map(|column| Shape::of(column, measured.rows))
                .collect::<PackResult<Vec<Shape>>>()?,
        })
    }
}

/// The description of a snapshot in answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Kept {
    pub name: String,
    pub taken_ms: u64,
    pub file: String,
    pub rows: u64,
    pub columns: usize,
}

impl Kept {
    fn of(name: &str, snapshot: &Snapshot) -> Self {
        Self {
            name: name.to_string(),
            taken_ms: snapshot.taken_ms,
            file: snapshot.file.clone(),
            rows: snapshot.rows,
            columns: snapshot.columns.len(),
        }
    }
}

/// Keys sort by name and then by time. The name is in hexadecimal digits, so that no character
/// in it can reach into another name.
fn folder(name: &str) -> String {
    let digits: String = name.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("snapshot/{digits}/")
}

fn key(name: &str, taken_ms: u64) -> String {
    format!("{}{taken_ms:015}", folder(name))
}

fn name_in(key: &str) -> Option<String> {
    let digits = key.strip_prefix("snapshot/")?.split('/').next()?;
    let bytes: Option<Vec<u8>> = (0..digits.len() / 2)
        .map(|at| u8::from_str_radix(digits.get(2 * at..2 * at + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
}

fn parse(bytes: &[u8], name: &str) -> PackResult<Snapshot> {
    let snapshot: Snapshot = serde_json::from_slice(bytes)
        .map_err(|_| PackError::internal(format!("the kept profile `{name}` is damaged")))?;
    if snapshot.format != FORMAT {
        return Err(PackError::unsupported(format!(
            "the kept profile `{name}` is from another version; keep a new one"
        )));
    }
    Ok(snapshot)
}

/// Every entry of the store below a prefix, one page after the other.
fn each_entry(
    host: &dyn Host,
    prefix: &str,
    each: &mut dyn FnMut(&str, &[u8]) -> PackResult<()>,
) -> PackResult<()> {
    let mut after: Option<String> = None;
    loop {
        let page = host.store_scan(prefix, after.as_deref(), PAGE)?;
        for entry in &page {
            each(&entry.key, &entry.value.0)?;
        }
        match page.last() {
            Some(last) if page.len() == PAGE as usize => after = Some(last.key.clone()),
            _ => return Ok(()),
        }
    }
}

/// Keeps a snapshot and drops the oldest ones of the name when there are many.
pub fn keep(host: &dyn Host, name: &str, snapshot: &Snapshot) -> PackResult<Kept> {
    let mut keys = Vec::new();
    each_entry(host, &folder(name), &mut |key, _| {
        keys.push(key.to_string());
        Ok(())
    })?;
    let new = key(name, snapshot.taken_ms);
    keys.retain(|key| *key != new);
    let extra = (keys.len() + 1).saturating_sub(MOST_KEPT);
    let mut operations = vec![StoreOp::Put {
        key: new,
        value: lattice_pack_sdk::Bytes(serde_json::to_vec(snapshot)?),
        expected: None,
    }];
    operations.extend(keys.into_iter().take(extra).map(|key| StoreOp::Delete {
        key,
        expected: None,
    }));
    host.store_apply(&operations)?;
    Ok(Kept::of(name, snapshot))
}

/// A kept snapshot, the newest one when no time is given.
pub fn load(host: &dyn Host, name: &str, taken_ms: Option<u64>) -> PackResult<Snapshot> {
    let missing = || {
        PackError::new(
            lattice_pack_sdk::ErrorCode::NotFound,
            format!("there is no kept profile `{name}`"),
        )
        .at("/baseline")
    };
    if let Some(time) = taken_ms {
        let entry = host.store_get(&key(name, time))?.ok_or_else(missing)?;
        return parse(&entry.value.0, name);
    }
    let mut newest: Option<Vec<u8>> = None;
    each_entry(host, &folder(name), &mut |_, value| {
        newest = Some(value.to_vec());
        Ok(())
    })?;
    parse(&newest.ok_or_else(missing)?, name)
}

/// Kept snapshots, the newest first.
pub fn list(host: &dyn Host, name: Option<&str>) -> PackResult<Vec<Kept>> {
    let prefix = name.map_or_else(|| "snapshot/".to_string(), folder);
    let mut all = Vec::new();
    each_entry(host, &prefix, &mut |key, value| {
        let name = name_in(key).unwrap_or_default();
        all.push(Kept::of(&name, &parse(value, &name)?));
        Ok(())
    })?;
    all.sort_by(|a, b| (b.taken_ms, &a.name).cmp(&(a.taken_ms, &b.name)));
    Ok(all)
}

/// Deletes one snapshot or all of a name, and says how many there were.
pub fn forget(host: &dyn Host, name: &str, taken_ms: Option<u64>) -> PackResult<u64> {
    let mut operations = Vec::new();
    each_entry(host, &folder(name), &mut |found, _| {
        if taken_ms.is_none_or(|time| key(name, time) == found) {
            operations.push(StoreOp::Delete {
                key: found.to_string(),
                expected: None,
            });
        }
        Ok(())
    })?;
    if !operations.is_empty() {
        host.store_apply(&operations)?;
    }
    Ok(operations.len() as u64)
}

/// How alike the values of a new column and of an old one are, from 0 to 1.
pub fn likeness(old: &Shape, new: &First, old_rows: u64, new_rows: u64) -> f64 {
    let (before, after) = (old_rows - old.missing.min(old_rows), new.present(new_rows));
    if old.kind != new.kind || before == 0 || after == 0 {
        return 0.0;
    }
    let new_distinct = new
        .distinct
        .as_ref()
        .map_or(0, |distinct| distinct.count().0);
    let is_key = old.kind != Kind::Real && old.unique == Some(true);
    if is_key && new_distinct as f64 > 0.95 * after as f64 {
        // WHY: keys of two files can have no value in common, and any two keys look alike.
        return 0.6;
    }
    if let (Some(spread), Some(numbers)) = (&old.spread, &new.numbers) {
        let shares = numbers.quantiles.shares(&spread.edges);
        let mut below = 0;
        let farthest = spread
            .counts
            .iter()
            .zip(shares)
            .map(|(count, share)| {
                below += count;
                (below as f64 / before as f64 - share).abs()
            })
            .fold(0.0, f64::max);
        return 1.0 - farthest;
    }
    let Some(values) = &old.values else {
        let share = |distinct: u64, rows: u64| distinct as f64 / rows as f64;
        let apart = share(old.distinct.unwrap_or(0), before) - share(new_distinct, after);
        // WHY: that both columns have many different texts says little about what they are.
        return 0.6 * (1.0 - apart.abs());
    };
    let (frequent, _) = new.frequent.most(MOST_VALUES);
    let shared = values
        .list
        .iter()
        .filter(|value| frequent.contains(&value.hash()))
        .count();
    let share = shared as f64 / values.list.len().max(frequent.len()).max(1) as f64;
    // WHY: any two columns of yes and no have the same values.
    if values.list.len() <= 3 {
        0.6 * share
    } else {
        share
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_survive_as_keys() {
        for name in ["sales", "월별 매출/1", "a/../b"] {
            assert_eq!(name_in(&key(name, 5)).as_deref(), Some(name));
        }
        assert!(!key("ab", 1).starts_with(&folder("a")));
        assert!(key("a", 999) < key("a", 1_000));
    }
}
