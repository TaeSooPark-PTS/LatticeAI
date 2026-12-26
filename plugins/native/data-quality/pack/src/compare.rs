//! The action `compare`: what changed between two tables.

use std::collections::HashMap;

use lattice_pack_sdk::{Host, Outcome, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::column::{Against, First};
use crate::drift::{drift, Drift};
use crate::issues::share;
use crate::measure::{measure, positions, Column};
use crate::message::{count, particle, percent, rows, say, Message};
use crate::number::{rounded, Kind};
use crate::snapshot::{keep, likeness, load, unique, Kept, Shape, Snapshot};
use crate::table::{Stage, Table};

/// How sure a new name must be, from 0 to 1.
const RENAMED: f64 = 0.6;
/// Values that are listed in a finding.
const LISTED: usize = 5;
/// Factors between units, such as won and thousands of won or metres and kilometres.
const SCALES: [f64; 5] = [10.0, 100.0, 1_000.0, 10_000.0, 1_000_000.0];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    name: String,
    taken_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Limits {
    psi: f64,
    missing: f64,
    rows: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            psi: 0.2,
            missing: 0.05,
            rows: 0.5,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompareInput {
    baseline: Option<Baseline>,
    #[serde(default)]
    limits: Limits,
    save_as: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Severity {
    Breaking,
    Warning,
    Info,
}

#[derive(Debug, Serialize)]
struct Finding {
    #[serde(skip_serializing_if = "Option::is_none")]
    column: Option<String>,
    kind: &'static str,
    severity: Severity,
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    psi: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ks: Option<Value>,
    message: Message,
}

impl Finding {
    fn new(column: Option<&str>, kind: &'static str, severity: Severity, message: Message) -> Self {
        Self {
            column: column.map(str::to_string),
            kind,
            severity,
            before: None,
            after: None,
            psi: None,
            ks: None,
            message,
        }
    }

    fn from(mut self, before: impl Into<Value>, after: impl Into<Value>) -> Self {
        self.before = Some(before.into());
        self.after = Some(after.into());
        self
    }
}

#[derive(Debug, Serialize)]
struct Side {
    file: String,
    rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    taken_ms: Option<u64>,
}

#[derive(Debug, Serialize)]
struct Pair {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    was: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    psi: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ks: Option<Value>,
    missing_before: f64,
    missing_after: f64,
}

#[derive(Debug, Serialize)]
struct CompareOutput {
    before: Side,
    after: Side,
    verdict: &'static str,
    findings: Vec<Finding>,
    columns: Vec<Pair>,
    #[serde(skip_serializing_if = "Option::is_none")]
    saved: Option<Kept>,
}

pub fn compare(host: &dyn Host, request: &Request, input: &CompareInput) -> PackResult<Outcome> {
    let table = Table::one(host, request, "table")?
        .ok_or_else(|| PackError::invalid("a table is needed"))?;
    let file = Table::one(host, request, "baseline")?;
    let (old, taken_ms, stage) = match (&input.baseline, file) {
        (Some(wanted), None) => {
            let old = load(host, &wanted.name, wanted.taken_ms)?;
            let taken = old.taken_ms;
            (old, Some(taken), Stage { from: 0, to: 1_000 })
        }
        (None, Some(file)) => {
            let columns = positions(&file, &[])?;
            let stage = Stage { from: 0, to: 500 };
            let measured = measure(&file, &columns, 1, stage, &mut |_, _| Vec::new())?;
            let old = Snapshot::of(&file, &measured, request.now_ms)?;
            (
                old,
                None,
                Stage {
                    from: 500,
                    to: 1_000,
                },
            )
        }
        _ => {
            return Err(PackError::invalid(
                "give either an earlier file or the name of a kept profile",
            )
            .at("/baseline"));
        }
    };

    let columns = positions(&table, &[])?;
    let mut partners: Vec<Option<usize>> = Vec::new();
    let measured = measure(&table, &columns, 1, stage, &mut |rows, firsts| {
        partners = matched(&old, firsts, rows);
        partners
            .iter()
            .map(|partner| wanted(partner.and_then(|at| old.columns.get(at))))
            .collect()
    })?;

    let mut findings = shape(
        &old,
        measured.rows,
        &measured.columns,
        &partners,
        &input.limits,
    );
    if let (Some(0), Some(repeats)) = (old.repeated_rows, &measured.repeated_rows) {
        if repeats.again > 0 {
            let again = count(repeats.again);
            let message = say(
                format!(
                    "Repeated rows that were not there before: {}.",
                    rows(repeats.again)
                ),
                format!("전에 없던 중복 행이 {again}개 생겼습니다."),
            );
            findings.push(
                Finding::new(None, "repeated_rows", Severity::Warning, message)
                    .from(0, repeats.again),
            );
        }
    }
    let mut pairs = Vec::new();
    for (column, partner) in measured.columns.iter().zip(&partners) {
        if let Some(shape) = partner.and_then(|at| old.columns.get(at)) {
            let both = Both {
                old: shape,
                new: column,
                old_rows: old.rows,
                new_rows: measured.rows,
            };
            pairs.push(both.compare(&input.limits, &mut findings));
        }
    }
    findings.sort_by_key(|finding| finding.severity);
    let verdict = match findings.first().map(|finding| finding.severity) {
        Some(Severity::Breaking) => "breaking",
        Some(_) => "changed",
        None => "same",
    };
    let saved = match &input.save_as {
        Some(name) => Some(keep(
            host,
            name,
            &Snapshot::of(&table, &measured, request.now_ms)?,
        )?),
        None => None,
    };
    Outcome::of(&CompareOutput {
        before: Side {
            file: old.file.clone(),
            rows: old.rows,
            taken_ms,
        },
        after: Side {
            file: table.origin().file,
            rows: measured.rows,
            taken_ms: None,
        },
        verdict,
        findings,
        columns: pairs,
        saved,
    })
}

/// What the second reading has to count for a comparison with this column.
fn wanted(old: Option<&Shape>) -> Against {
    let Some(old) = old else {
        return Against::default();
    };
    Against {
        edges: old
            .spread
            .as_ref()
            .map(|spread| spread.edges.clone())
            .unwrap_or_default(),
        values: old
            .values
            .as_ref()
            .map(|values| values.list.iter().map(|value| value.hash()).collect())
            .unwrap_or_default(),
    }
}

/// The earlier column of every new one: that of the same name, or one with other names but
/// values so alike that it was renamed.
fn matched(old: &Snapshot, firsts: &[First], new_rows: u64) -> Vec<Option<usize>> {
    let by_name: HashMap<&str, usize> = old
        .columns
        .iter()
        .enumerate()
        .map(|(at, shape)| (shape.name.as_str(), at))
        .collect();
    let mut partners: Vec<Option<usize>> = firsts
        .iter()
        .map(|first| by_name.get(first.name.as_str()).copied())
        .collect();
    let mut open: Vec<usize> = (0..old.columns.len()).collect();
    open.retain(|at| !partners.contains(&Some(*at)));
    let mut ideas: Vec<(f64, usize, usize)> = Vec::new();
    for (new, first) in firsts
        .iter()
        .enumerate()
        .filter(|(new, _)| partners[*new].is_none())
    {
        for at in &open {
            let shape = &old.columns[*at];
            let values = likeness(shape, first, old.rows, new_rows);
            if values >= 0.5 {
                let place = if new == *at { 0.1 } else { 0.0 };
                let score = 0.7 * values + 0.3 * alike(&shape.name, &first.name) + place;
                ideas.push((score, new, *at));
            }
        }
    }
    ideas.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    for (score, new, at) in ideas {
        if score >= RENAMED && partners[new].is_none() && !partners.contains(&Some(at)) {
            partners[new] = Some(at);
        }
    }
    partners
}

/// Share of the letter pairs that two names have in common, whatever their case and separators.
fn alike(a: &str, b: &str) -> f64 {
    let pairs = |name: &str| -> Vec<(char, char)> {
        let letters: Vec<char> = std::iter::once(' ')
            .chain(
                name.to_lowercase()
                    .chars()
                    .filter(|letter| letter.is_alphanumeric()),
            )
            .chain(std::iter::once(' '))
            .collect();
        letters.windows(2).map(|pair| (pair[0], pair[1])).collect()
    };
    let (a, mut b) = (pairs(a), pairs(b));
    let all = a.len() + b.len();
    let mut shared = 0;
    for pair in a {
        if let Some(at) = b.iter().position(|other| *other == pair) {
            b.swap_remove(at);
            shared += 1;
        }
    }
    2.0 * f64::from(shared) / all.max(1) as f64
}

/// Columns that came, went or moved, and the number of rows.
fn shape(
    old: &Snapshot,
    new_rows: u64,
    columns: &[Column],
    partners: &[Option<usize>],
    limits: &Limits,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    if new_rows == 0 && old.rows > 0 {
        let message = say(
            "The table has no rows any more.",
            "표에 행이 하나도 없습니다.",
        );
        findings.push(
            Finding::new(None, "no_rows", Severity::Breaking, message).from(old.rows, new_rows),
        );
    } else if old.rows > 0 {
        let change = new_rows as f64 / old.rows as f64 - 1.0;
        if change.abs() >= limits.rows {
            let (before, after) = (count(old.rows), count(new_rows));
            let message = say(
                format!("The number of rows went from {before} to {after}."),
                format!("행 수가 {before}개에서 {after}개로 바뀌었습니다."),
            );
            findings.push(
                Finding::new(None, "row_count", Severity::Warning, message)
                    .from(old.rows, new_rows),
            );
        }
    }
    for (at, shape) in old.columns.iter().enumerate() {
        if !partners.contains(&Some(at)) {
            let message = say("The column is gone.", "열이 없어졌습니다.");
            let mut finding =
                Finding::new(Some(&shape.name), "removed", Severity::Breaking, message);
            finding.before = Some(shape.data_type.clone().into());
            findings.push(finding);
        }
    }
    for (column, partner) in columns.iter().zip(partners) {
        let first = &column.first;
        let Some(shape) = partner.and_then(|at| old.columns.get(at)) else {
            let message = say("The column is new.", "새로 생긴 열입니다.");
            let mut finding = Finding::new(Some(&first.name), "added", Severity::Info, message);
            finding.after = Some(data_parquet::value::type_name(&first.data_type).into());
            findings.push(finding);
            continue;
        };
        if shape.name != first.name {
            let (was, now) = (&shape.name, &first.name);
            let message = say(
                format!("The column seems to be `{was}` under a new name."),
                format!(
                    "`{was}`{} `{now}`{} 이름이 바뀐 것으로 보입니다.",
                    particle(was, "이", "가"),
                    // WHY: names that end in ㄹ take the short form.
                    toward(now)
                ),
            );
            findings.push(
                Finding::new(Some(now), "renamed", Severity::Breaking, message)
                    .from(was.clone(), now.clone()),
            );
        }
    }
    let order: Vec<usize> = partners.iter().flatten().copied().collect();
    if order.windows(2).any(|pair| pair[0] > pair[1]) {
        let message = say(
            "The columns are in another order.",
            "열의 순서가 바뀌었습니다.",
        );
        findings.push(Finding::new(None, "order", Severity::Info, message));
    }
    findings
}

fn toward(name: &str) -> &'static str {
    match name.chars().rev().find(|last| last.is_alphanumeric()) {
        Some(last @ '가'..='힣') if (last as u32 - '가' as u32) % 28 == 8 => "로",
        Some('l' | 'L' | 'r' | 'R' | '1' | '7' | '8') => "로",
        _ => particle(name, "으로", "로"),
    }
}

/// A column before and after.
struct Both<'a> {
    old: &'a Shape,
    new: &'a Column,
    old_rows: u64,
    new_rows: u64,
}

impl Both<'_> {
    fn finding(&self, kind: &'static str, severity: Severity, message: Message) -> Finding {
        Finding::new(Some(&self.new.first.name), kind, severity, message)
    }

    fn compare(&self, limits: &Limits, findings: &mut Vec<Finding>) -> Pair {
        let first = &self.new.first;
        self.types(findings);
        let missing_before = share(self.old.missing, self.old_rows);
        let missing_after = share(first.missing, self.new_rows);
        self.missing(limits, (missing_before, missing_after), findings);
        self.keys(findings);
        let drift = self.drift();
        let renamed = (self.old.name != first.name).then(|| self.old.name.clone());
        let mut pair = Pair {
            name: first.name.clone(),
            was: renamed,
            psi: None,
            ks: None,
            missing_before,
            missing_after,
        };
        if let Some(drift) = drift {
            pair.psi = Some(rounded(drift.psi));
            pair.ks = drift.ks.map(rounded);
            self.spread(limits, drift, findings);
        }
        self.values(findings);
        pair
    }

    fn types(&self, findings: &mut Vec<Finding>) {
        let first = &self.new.first;
        let (was, now) = (
            &self.old.data_type,
            data_parquet::value::type_name(&first.data_type),
        );
        if *was != now {
            let (kind, severity) = match (self.old.kind, first.kind) {
                (before, after) if before == after => ("type_detail", Severity::Info),
                (Kind::Whole, Kind::Real) => ("type_changed", Severity::Warning),
                _ => ("type_changed", Severity::Breaking),
            };
            let message = say(
                format!("The type went from {was} to {now}."),
                format!("자료형이 {was}에서 {now}{} 바뀌었습니다.", toward(&now)),
            );
            findings.push(self.finding(kind, severity, message).from(was.clone(), now));
        }
    }

    fn missing(&self, limits: &Limits, (before, after): (f64, f64), findings: &mut Vec<Finding>) {
        let missing = self.new.first.missing;
        if missing == self.new_rows && missing > 0 && self.old.missing < self.old_rows {
            let message = say("The column is empty now.", "열이 모두 비었습니다.");
            let finding = self.finding("became_empty", Severity::Breaking, message);
            findings.push(finding.from(before, after));
        } else if (after - before).abs() >= limits.missing && self.new_rows > 0 {
            let (was, now) = (percent(before), percent(after));
            let message = say(
                format!("Missing values went from {was} to {now}."),
                format!("빈 값이 {was}에서 {now}{} 바뀌었습니다.", "로"),
            );
            let finding = self.finding("missing", Severity::Warning, message);
            findings.push(finding.from(before, after));
        } else if self.old.missing == 0 && missing > 0 && self.old_rows > 0 {
            let message = say(
                format!(
                    "Before, every row had a value; now some have none: {}.",
                    rows(missing)
                ),
                format!(
                    "전에는 모두 차 있었는데 {}개 행이 비었습니다.",
                    count(missing)
                ),
            );
            let finding = self.finding("first_missing", Severity::Warning, message);
            findings.push(finding.from(before, after));
        }
    }

    fn keys(&self, findings: &mut Vec<Finding>) {
        let key = matches!(self.old.kind, Kind::Whole | Kind::Text | Kind::Other);
        let was = self.old.unique == Some(true) && self.old_rows - self.old.missing >= 20;
        if key && was && unique(self.new, self.new_rows) == Some(false) {
            let message = say(
                "Values repeat, and before each was there once.",
                "전에는 모두 고유했는데 겹치는 값이 생겼습니다.",
            );
            let finding = self.finding("no_longer_unique", Severity::Breaking, message);
            findings.push(finding.from(true, false));
        }
    }

    fn drift(&self) -> Option<Drift> {
        let second = &self.new.second;
        // WHY: numbers that only identify something grow with every file.
        if self.old.unique == Some(true) && self.old.kind != Kind::Real {
            return None;
        }
        if let (Some(spread), Some(_)) = (&self.old.spread, &self.new.first.numbers) {
            return drift(&spread.counts, &second.against_edges, true);
        }
        let values = self.old.values.as_ref()?;
        let present = self.new.first.present(self.new_rows);
        let mut before: Vec<u64> = values.list.iter().map(|value| value.count).collect();
        let mut after: Vec<u64> = values
            .list
            .iter()
            .map(|value| self.now(value.hash()))
            .collect();
        let old_present = self.old_rows - self.old.missing;
        before.push(old_present.saturating_sub(before.iter().sum()));
        after.push(present.saturating_sub(after.iter().sum()));
        drift(&before, &after, false)
    }

    fn now(&self, hash: u128) -> u64 {
        self.new
            .second
            .against_values
            .get(&hash)
            .copied()
            .unwrap_or(0)
    }

    fn spread(&self, limits: &Limits, drift: Drift, findings: &mut Vec<Finding>) {
        let first = &self.new.first;
        // WHY: dates move on with every file.
        if first.kind == Kind::Time {
            return;
        }
        let with = |mut finding: Finding| {
            finding.psi = Some(rounded(drift.psi));
            finding.ks = drift.ks.map(rounded);
            finding
        };
        let changed = drift.is_change(limits.psi);
        if let (Some(old), Some(numbers)) = (&self.old.spread, &first.numbers) {
            if changed {
                let middle = |counts: &[u64]| -> Option<f64> {
                    let half = counts.iter().sum::<u64>().div_ceil(2);
                    let mut below = 0;
                    let at = counts.iter().position(|count| {
                        below += count;
                        below >= half
                    })?;
                    Some(old.edges.get(at).copied().unwrap_or(old.largest))
                };
                let before = middle(&old.counts).map_or(Value::Null, rounded);
                let after = numbers
                    .quantiles
                    .at(&[0.5])
                    .first()
                    .map_or(Value::Null, |m| rounded(*m));
                let finding = match self.scale(drift.ks.unwrap_or(0.0)) {
                    Some(scale) => {
                        let message = say(
                            format!("The values look {scale} as large, as if the unit changed."),
                            format!("값이 {scale} 수준입니다. 단위가 바뀐 것으로 보입니다."),
                        );
                        self.finding("unit_changed", Severity::Breaking, message)
                    }
                    None => {
                        let message = say(
                            format!("The values are spread differently; the middle went from {before} to {after}."),
                            format!("값의 분포가 달라졌습니다. 가운데 값이 {before}에서 {after}입니다."),
                        );
                        self.finding("distribution", Severity::Warning, message)
                    }
                };
                findings.push(with(finding.from(before, after)));
            }
            if numbers.negatives > 0 && old.smallest >= 0.0 {
                let message = say(
                    format!(
                        "Numbers below zero, which were not there before: {}.",
                        rows(numbers.negatives)
                    ),
                    format!(
                        "전에 없던 음수가 {}개 행에 있습니다.",
                        count(numbers.negatives)
                    ),
                );
                let after = numbers.smallest.map_or(Value::Null, rounded);
                let finding = self.finding("first_negative", Severity::Warning, message);
                findings.push(finding.from(old.smallest_shown.clone(), after));
            }
        } else if changed {
            let message = say(
                "The shares of the values changed.",
                "값마다 차지하는 비율이 달라졌습니다.",
            );
            findings.push(with(self.finding(
                "distribution",
                Severity::Warning,
                message,
            )));
        }
    }

    /// The factor that brings the new values back to the old ones.
    fn scale(&self, ks: f64) -> Option<String> {
        let spread = self.old.spread.as_ref()?;
        let quantiles = &self.new.first.numbers.as_ref()?.quantiles;
        let total = spread.counts.iter().sum::<u64>().max(1) as f64;
        let distance = |factor: f64| {
            let edges: Vec<f64> = spread.edges.iter().map(|edge| edge * factor).collect();
            let mut below = 0;
            quantiles.shares(&edges).iter().zip(&spread.counts).fold(
                0.0,
                |most: f64, (now, old)| {
                    below += old;
                    most.max((below as f64 / total - now).abs())
                },
            )
        };
        // WHY: with a handful of values any factor fits somehow.
        if spread.edges.len() < 10 || ks < 0.3 {
            return None;
        }
        SCALES
            .iter()
            .flat_map(|scale| {
                [
                    (*scale, format!("×{scale}")),
                    (1.0 / scale, format!("1/{scale}")),
                ]
            })
            .map(|(factor, name)| (distance(factor), name))
            .filter(|(distance, _)| *distance < 0.1)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, name)| name)
    }

    /// Values that came or went.
    fn values(&self, findings: &mut Vec<Finding>) {
        let Some(old) = self
            .old
            .values
            .as_ref()
            .filter(|_| self.old.kind == self.new.first.kind)
        else {
            return;
        };
        let present = self.new.first.present(self.new_rows);
        if old.whole && self.old.unique != Some(true) {
            let known: u64 = old.list.iter().map(|value| self.now(value.hash())).sum();
            let other = present.saturating_sub(known);
            if other > 0 {
                let fresh: Vec<Value> = self
                    .new
                    .second
                    .top()
                    .into_iter()
                    .filter(|(hash, _)| !old.list.iter().any(|value| value.hash() == *hash))
                    .take(LISTED)
                    .map(|(_, common)| common.value.clone())
                    .collect();
                let names = listed(&fresh);
                let message = say(
                    format!(
                        "Values that were not there before, such as {names}: {}.",
                        rows(other)
                    ),
                    format!("{}개 행에 전에 없던 값이 있습니다: {names}.", count(other)),
                );
                let mut finding = self.finding("new_values", Severity::Warning, message);
                finding.after = Some(json!(fresh));
                findings.push(finding);
            }
        }
        let old_present = (self.old_rows - self.old.missing).max(1) as f64;
        let gone: Vec<Value> = old
            .list
            .iter()
            // WHY: a value that was rare can be missing from a short file by chance.
            .filter(|value| value.count as f64 / old_present * present as f64 >= 10.0)
            .filter(|value| self.now(value.hash()) == 0)
            .take(LISTED)
            .map(|value| value.value.clone())
            .collect();
        if !gone.is_empty() {
            let names = listed(&gone);
            let message = say(
                format!("Values that were common are gone: {names}."),
                format!("흔하던 값이 없어졌습니다: {names}."),
            );
            let mut finding = self.finding("lost_values", Severity::Warning, message);
            finding.before = Some(json!(gone));
            findings.push(finding);
        }
    }
}

fn listed(values: &[Value]) -> String {
    let names: Vec<String> = values
        .iter()
        .map(|value| match value {
            Value::String(text) => format!("\"{text}\""),
            other => other.to_string(),
        })
        .collect();
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_look_alike_count_as_such() {
        assert!((alike("order_id", "OrderID") - 1.0).abs() < 1e-12);
        assert!(alike("customer_name", "cust_name") > 0.6);
        assert!(alike("amount", "city") < 0.1);
        assert_eq!(
            ["서울", "금액", "도시", "total"].map(toward),
            ["로", "으로", "로", "로"]
        );
    }
}
