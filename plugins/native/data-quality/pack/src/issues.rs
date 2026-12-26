//! What looks wrong in a table, in words.

use arrow::datatypes::DataType;
use lattice_pack_sdk::PackResult;
use serde::Serialize;

use crate::column::example;
use crate::measure::{Column, Measured};
use crate::message::{count, particle, percent, rows, say, Message};
use crate::number::Kind;
use crate::text::{short, Example, Form, Tally};

/// Milliseconds of a day.
const DAY: f64 = 86_400_000.0;
/// Days that people and programs write for "no date": 1900-01-01, 1970-01-01 and 9999-12-31.
const NO_DATES: [f64; 3] = [-25_567.0 * DAY, 0.0, 2_932_896.0 * DAY];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    High,
    Medium,
    Low,
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<String>,
    pub kind: &'static str,
    pub severity: Severity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
    pub message: Message,
}

/// Collects the issues of one column.
struct Finder<'a> {
    column: &'a Column,
    rows: u64,
    issues: Vec<Issue>,
}

impl Finder<'_> {
    fn add(
        &mut self,
        kind: &'static str,
        severity: Severity,
        found: u64,
        examples: &[Example],
        message: Message,
    ) {
        self.issues.push(Issue {
            column: Some(self.column.first.name.clone()),
            kind,
            severity,
            rows: Some(found),
            share: Some(share(found, self.rows)),
            examples: examples.to_vec(),
            message,
        });
    }

    /// Adds an issue for a tally that is not empty.
    fn tally(&mut self, kind: &'static str, severity: Severity, tally: &Tally, en: &str, ko: &str) {
        if tally.rows > 0 {
            let message = say(
                format!("{en}: {}.", rows(tally.rows)),
                format!("{}개 행에 {ko}.", count(tally.rows)),
            );
            self.add(kind, severity, tally.rows, &tally.examples, message);
        }
    }
}

pub fn share(part: u64, whole: u64) -> f64 {
    let share = part as f64 / whole.max(1) as f64;
    // WHY: four digits show one row in ten thousand, and more would only be noise.
    if part > 0 && share < 1e-4 {
        share
    } else {
        (share * 1e4).round() / 1e4
    }
}

/// Every issue, the most severe first.
pub fn find(measured: &Measured, now_ms: u64) -> PackResult<Vec<Issue>> {
    let mut issues = Vec::new();
    if let Some(repeats) = measured
        .repeated_rows
        .as_ref()
        .filter(|repeats| repeats.again > 0)
    {
        issues.push(Issue {
            column: None,
            kind: "repeated_rows",
            severity: Severity::Medium,
            rows: Some(repeats.again),
            share: Some(share(repeats.again, measured.rows)),
            examples: Vec::new(),
            message: say(
                format!(
                    "Repeated rows, the same in every column: {}.",
                    rows(repeats.again)
                ),
                format!(
                    "{}개 행이 앞선 행과 모든 열에서 똑같습니다.",
                    count(repeats.again)
                ),
            ),
        });
    }
    for (index, column) in measured.columns.iter().enumerate() {
        let mut finder = Finder {
            column,
            rows: measured.rows,
            issues: Vec::new(),
        };
        missing(&mut finder);
        if column.first.present(measured.rows) > 0 {
            values(&mut finder);
            texts(&mut finder);
            numbers(&mut finder)?;
            times(&mut finder, now_ms)?;
            twins(&mut finder, &measured.columns[..index]);
        }
        issues.append(&mut finder.issues);
    }
    issues.sort_by_key(|issue| issue.severity);
    Ok(issues)
}

fn missing(finder: &mut Finder<'_>) {
    let missing = finder.column.first.missing;
    if missing == 0 || finder.rows == 0 {
        return;
    }
    if missing == finder.rows {
        let message = say("The column is empty.", "열이 모두 비어 있습니다.");
        finder.add("empty_column", Severity::High, missing, &[], message);
        return;
    }
    let part = missing as f64 / finder.rows as f64;
    let severity = match part {
        part if part >= 0.5 => Severity::High,
        part if part >= 0.05 => Severity::Medium,
        _ => Severity::Low,
    };
    let message = say(
        format!("{} of the values are missing.", percent(part)),
        format!("값의 {}가 비어 있습니다.", percent(part)),
    );
    finder.add("missing", severity, missing, &[], message);
}

/// Constant columns, keys that repeat, and names written in two ways.
fn values(finder: &mut Finder<'_>) {
    let column = finder.column;
    let present = column.first.present(finder.rows);
    if present > 1
        && column
            .distinct(finder.rows)
            .is_some_and(|(distinct, _)| distinct == 1)
    {
        let message = say("Every value is the same.", "모든 값이 같습니다.");
        finder.add("constant", Severity::Low, present, &[], message);
    }
    if let Some(repeats) = &column.repeats {
        // WHY: when nearly all values differ, the column was meant to be a key.
        if repeats.again > 0 && present >= 20 && repeats.rows as f64 <= 0.05 * present as f64 {
            let examples: Vec<Example> = repeats
                .examples
                .iter()
                .map(|row| Example {
                    row: *row,
                    value: serde_json::Value::Null,
                })
                .collect();
            let message = say(
                format!(
                    "Nearly every value is unique, but not all: {} with a shared value.",
                    rows(repeats.rows)
                ),
                format!(
                    "거의 모든 값이 고유한데 {}개 행은 다른 행과 값이 겹칩니다.",
                    count(repeats.rows)
                ),
            );
            finder.add(
                "repeated_key",
                Severity::High,
                repeats.rows,
                &examples,
                message,
            );
        }
    }
    if column.first.kind == Kind::Text {
        variants(finder);
    }
}

/// Frequent values that differ only in case or spaces.
fn variants(finder: &mut Finder<'_>) {
    let top = finder.column.second.top();
    let folded = |text: &str| -> String {
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    let mut groups: Vec<(String, Vec<(&str, u64)>)> = Vec::new();
    for (_, common) in &top {
        let Some(text) = common.value.as_str() else {
            continue;
        };
        let key = folded(text);
        match groups.iter_mut().find(|(known, _)| *known == key) {
            Some((_, same)) => same.push((text, common.count)),
            None => groups.push((key, vec![(text, common.count)])),
        }
    }
    let written: Vec<&(String, Vec<(&str, u64)>)> = groups
        .iter()
        .filter(|(key, same)| !key.is_empty() && same.len() > 1)
        .collect();
    let Some((_, first)) = written.first() else {
        return;
    };
    let names: Vec<String> = first
        .iter()
        .take(3)
        .map(|(text, _)| format!("\"{}\"", short(text)))
        .collect();
    let found = written
        .iter()
        .flat_map(|(_, same)| same.iter().skip(1))
        .map(|(_, count)| count)
        .sum();
    let names = names.join(", ");
    let message = say(
        format!("The same value is written in several ways, such as {names}."),
        format!("같은 값이 {names}처럼 다르게 적혀 있습니다."),
    );
    finder.add("spelling_variants", Severity::Medium, found, &[], message);
}

fn texts(finder: &mut Finder<'_>) {
    let Some(texts) = &finder.column.first.texts else {
        return;
    };
    finder.tally(
        "blank",
        Severity::Medium,
        &texts.blank,
        "Empty text instead of a missing value",
        "결측 대신 빈 글자가 들어 있습니다",
    );
    if let Some(Example { value, .. }) = texts.placeholder.examples.first() {
        let shown = value.as_str().unwrap_or_default();
        finder.tally(
            "placeholder",
            Severity::Medium,
            &texts.placeholder,
            &format!("Stand-in for a missing value, such as \"{shown}\""),
            &format!("\"{shown}\"처럼 결측을 대신하는 글자가 있습니다"),
        );
    }
    finder.tally(
        "outer_spaces",
        Severity::Low,
        &texts.padded,
        "Space at the beginning or the end",
        "앞이나 뒤에 공백이 붙은 값이 있습니다",
    );
    finder.tally(
        "broken_characters",
        Severity::High,
        &texts.broken,
        "Broken characters",
        "깨진 글자가 있습니다",
    );
    let formed = texts.formed();
    let Some((form, same, different)) = texts.form() else {
        return;
    };
    let (en, ko) = match form {
        Form::Number => ("numbers", "숫자"),
        Form::Date => ("dates", "날짜"),
        Form::Email => ("e-mail addresses", "이메일 주소"),
        Form::Link => ("links", "링크"),
        Form::Other => return,
    };
    if same == formed && matches!(form, Form::Number | Form::Date) {
        let message = say(
            format!("The column holds {en} as text."),
            format!("{ko}가 글자로 저장되어 있습니다."),
        );
        finder.add("stored_as_text", Severity::Medium, same, &[], message);
    } else if same < formed && same as f64 >= 0.8 * formed as f64 {
        let message = say(
            format!(
                "Most values are {en}, but not all: {} with something else.",
                rows(formed - same)
            ),
            format!(
                "대부분 {ko}인데 {}개 행에는 다른 값이 있습니다.",
                count(formed - same)
            ),
        );
        finder.add(
            "mixed_values",
            Severity::High,
            formed - same,
            &different,
            message,
        );
    }
}

fn numbers(finder: &mut Finder<'_>) -> PackResult<()> {
    let column = finder.column;
    let Some(numbers) = &column.first.numbers else {
        return Ok(());
    };
    let none = numbers.not_a_number + numbers.infinite;
    if none > 0 {
        let message = say(
            format!("NaN or infinity instead of a number: {}.", rows(none)),
            format!(
                "{}개 행에 숫자가 아닌 NaN이나 무한대가 있습니다.",
                count(none)
            ),
        );
        finder.add("not_a_number", Severity::Medium, none, &[], message);
    }
    let outliers = &column.second.outliers;
    if outliers.rows > 0 {
        let present = column.first.present(finder.rows);
        let examples = outliers
            .examples()
            .map(|(row, value)| example(row, value, &column.first.data_type))
            .collect::<PackResult<Vec<Example>>>()?;
        let farthest = examples
            .first()
            .map(|example| plain(&example.value))
            .unwrap_or_default();
        // WHY: when many values lie far out, the column has a long tail and no mistakes.
        let few = outliers.rows as f64 <= 0.01 * present as f64;
        let message = if few {
            say(
                format!(
                    "Values far from all others, such as {farthest}: {}.",
                    rows(outliers.rows)
                ),
                format!(
                    "{}개 행의 값이 {farthest}처럼 나머지와 동떨어져 있습니다.",
                    count(outliers.rows)
                ),
            )
        } else {
            say(
                format!("The values have a long tail, up to {farthest}."),
                format!("값이 {farthest}까지 길게 퍼져 있습니다."),
            )
        };
        let severity = if few { Severity::Medium } else { Severity::Low };
        let kind = if few { "outliers" } else { "long_tail" };
        finder.add(kind, severity, outliers.rows, &examples, message);
    }
    Ok(())
}

fn plain(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Dates that stand for "none", and dates that are still to come.
fn times(finder: &mut Finder<'_>, now_ms: u64) -> PackResult<()> {
    let column = finder.column;
    let data_type = &column.first.data_type;
    let dated = matches!(
        data_type,
        DataType::Date32 | DataType::Date64 | DataType::Timestamp(..)
    );
    let Some(numbers) = column.first.numbers.as_ref().filter(|_| dated) else {
        return Ok(());
    };
    for none in NO_DATES {
        let shown = crate::number::shown(none, data_type)?;
        let found = column
            .second
            .common
            .values()
            .find(|common| common.value == shown);
        if let Some(common) = found.filter(|_| column.first.present(finder.rows) > 1) {
            let shown = plain(&shown);
            let message = say(
                format!(
                    "{shown}, which often stands for no date: {}.",
                    rows(common.count)
                ),
                format!(
                    "{}개 행이 {shown}입니다. 날짜가 없을 때 흔히 쓰는 값입니다.",
                    count(common.count)
                ),
            );
            finder.add(
                "placeholder_date",
                Severity::Medium,
                common.count,
                &[],
                message,
            );
        }
    }
    let tomorrow = now_ms as f64 + DAY;
    let mostly_past = numbers
        .quantiles
        .at(&[0.9])
        .first()
        .is_some_and(|most| *most <= tomorrow);
    if let Some(largest) = numbers
        .largest
        .filter(|largest| *largest > tomorrow && mostly_past)
    {
        let shown = plain(&crate::number::shown(largest, data_type)?);
        let future = numbers
            .quantiles
            .shares(&[tomorrow])
            .first()
            .map_or(0.0, |past| 1.0 - past);
        let message = say(
            format!("Some dates are in the future, up to {shown}."),
            format!("{shown}까지 미래 날짜가 섞여 있습니다."),
        );
        finder.issues.push(Issue {
            column: Some(column.first.name.clone()),
            kind: "future_dates",
            severity: Severity::Medium,
            rows: None,
            share: Some((future * 1e4).round() / 1e4).filter(|share| *share > 0.0),
            examples: Vec::new(),
            message,
        });
    }
    Ok(())
}

/// An earlier column with the same value in every row.
fn twins(finder: &mut Finder<'_>, earlier: &[Column]) {
    let first = &finder.column.first;
    let distinct = finder
        .column
        .distinct(finder.rows)
        .map_or(0, |(distinct, _)| distinct);
    if first.distinct.is_none() || distinct < 2 {
        return;
    }
    let twin = earlier
        .iter()
        .map(|column| &column.first)
        .find(|other| other.distinct.is_some() && other.print == first.print);
    if let Some(twin) = twin {
        let name = &twin.name;
        let message = say(
            format!("The column has the same values as `{name}` in every row."),
            format!(
                "모든 행에서 `{name}`{} 값이 같습니다.",
                particle(name, "과", "와")
            ),
        );
        finder.add("same_as_column", Severity::Low, finder.rows, &[], message);
    }
}
