//! Turns what a model asks for into slides whose claims name their sources.

use std::cell::RefCell;

use lattice_render::deck::{Chart, ChartKind, DeckSlide, Point, Series};
use lattice_text::units::{check_answer, CheckSummary};
use serde_json::{json, Map, Value};

use super::sandbox::ToolError;
use super::sources::{cited, Cited, Sources};

/// Collects what the calculation check found in every text of one document.
#[derive(Default)]
pub(crate) struct Checked(pub(crate) RefCell<CheckSummary>);

impl Checked {
    /// The text with a note after each calculation that does not hold.
    pub(crate) fn text(&self, value: Option<&Value>) -> String {
        let (text, found) = check_answer(&text_of(value));
        let mut all = self.0.borrow_mut();
        all.verified += found.verified;
        all.wrong += found.wrong;
        all.unit_mismatch += found.unit_mismatch;
        all.undecided += found.undecided;
        text
    }
}

pub(crate) fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => lattice_base::pystr::py_str(other),
    }
}

/// A deck that is ready to be set, and what could not be confirmed in it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Composed {
    pub title: String,
    pub title_undecided: Vec<String>,
    pub slides: Vec<DeckSlide>,
    /// The places of the slides with the sources that each rests on.
    pub places: Vec<(usize, String, Vec<Cited>)>,
    /// Numbers that no source confirms. Without any source they are named but not marked.
    pub open: Vec<String>,
}

struct Composer<'c, 'a> {
    sources: &'c mut Sources<'a>,
    checked: &'c Checked,
    /// Whether the deck names any source, so that a number without one stands out.
    sourced: bool,
    deck: Composed,
}

fn names_sources(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, value)| {
            (key == "sources" && !cited(Some(value)).is_ok_and(|named| named.is_empty()))
                || names_sources(value)
        }),
        Value::Array(items) => items.iter().any(names_sources),
        _ => false,
    }
}

/// Builds the slides of a deck and checks every number in them against the sources they name.
///
/// A point without sources of its own rests on those of its slide, and then on those of the deck.
pub(crate) fn compose(
    title: &str,
    slides: &[Value],
    whole: Option<&Value>,
    sources: &mut Sources<'_>,
    checked: &Checked,
) -> Result<Composed, ToolError> {
    let whole = cited(whole)?;
    let sourced = !whole.is_empty() || slides.iter().any(names_sources);
    sources.check(&whole)?;
    let mut composer = Composer {
        sources,
        checked,
        sourced,
        deck: Composed::default(),
    };
    composer.deck.title_undecided = composer.open(title, &whole);
    composer.deck.title = checked.text(Some(&json!(title)));
    for (index, slide) in slides.iter().enumerate() {
        composer.slide(index, slide, &whole)?;
    }
    Ok(composer.deck)
}

fn own_or<'v>(own: &'v [Cited], outer: &'v [Cited]) -> &'v [Cited] {
    if own.is_empty() {
        outer
    } else {
        own
    }
}

impl Composer<'_, '_> {
    /// The numbers of a text to mark as undecided.
    fn open(&mut self, text: &str, cited: &[Cited]) -> Vec<String> {
        let found = self.sources.unconfirmed(text, cited);
        self.keep_open(&found);
        if self.sourced {
            found
        } else {
            Vec::new()
        }
    }

    fn keep_open(&mut self, found: &[String]) {
        for number in found {
            if !self.deck.open.contains(number) {
                self.deck.open.push(number.clone());
            }
        }
    }

    fn slide(&mut self, index: usize, value: &Value, whole: &[Cited]) -> Result<(), ToolError> {
        let Value::Object(map) = value else {
            let title = text_of(Some(value));
            let title_undecided = self.open(&title, whole);
            self.deck.slides.push(DeckSlide {
                title: self.checked.text(Some(value)),
                title_undecided,
                ..DeckSlide::default()
            });
            return Ok(());
        };
        let own = cited(map.get("sources"))?;
        self.sources.check(&own)?;
        let sources = own_or(&own, whole).to_vec();
        let title_undecided = self.open(&text_of(map.get("title")), &sources);
        let points = ["bullets", "points", "body", "content"]
            .iter()
            .find_map(|key| map.get(*key));
        let lines = match points {
            Some(Value::Array(items)) => items.clone(),
            Some(other) => text_of(Some(other))
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| json!(line))
                .collect(),
            None => Vec::new(),
        };
        let mut points = Vec::with_capacity(lines.len());
        for (number, line) in lines.iter().enumerate() {
            points.push(self.point(index, number, line, &sources)?);
        }
        let chart = match map.get("chart") {
            Some(Value::Object(chart)) => Some(self.chart(index, chart, &sources)?),
            _ => None,
        };
        self.deck.slides.push(DeckSlide {
            title: self.checked.text(map.get("title")),
            title_undecided,
            points,
            chart,
        });
        Ok(())
    }

    fn point(
        &mut self,
        slide: usize,
        number: usize,
        value: &Value,
        outer: &[Cited],
    ) -> Result<Point, ToolError> {
        let (text, own) = match value {
            Value::Object(map) => (
                map.get("text").or_else(|| map.get("title")),
                cited(map.get("sources").or_else(|| map.get("source")))?,
            ),
            other => (Some(other), Vec::new()),
        };
        let cited = own_or(&own, outer);
        let sources = self.sources.check(cited)?;
        self.deck
            .places
            .push((slide, (number + 1).to_string(), cited.to_vec()));
        Ok(Point {
            undecided: self.open(&text_of(text), cited),
            text: self.checked.text(text),
            sources,
        })
    }

    fn chart(
        &mut self,
        slide: usize,
        map: &Map<String, Value>,
        outer: &[Cited],
    ) -> Result<Chart, ToolError> {
        let own = cited(map.get("sources"))?;
        let cited = own_or(&own, outer);
        let sources = self.sources.check(cited)?;
        let list = |value: Option<&Value>| value.and_then(Value::as_array).cloned();
        let categories: Vec<String> = list(map.get("categories").or_else(|| map.get("labels")))
            .unwrap_or_default()
            .iter()
            .map(|label| text_of(Some(label)))
            .collect();
        let title = text_of(map.get("title"));
        let mut undecided = self.sources.unconfirmed(&title, cited);
        let mut series = Vec::new();
        for one in list(map.get("series")).unwrap_or_default() {
            let name = text_of(one.get("name"));
            let mut values = Vec::new();
            for (at, raw) in list(one.get("values"))
                .unwrap_or_default()
                .iter()
                .enumerate()
            {
                let value = number(raw)?;
                let held = value.is_none_or(|value| self.sources.holds_value(value, cited));
                if !held {
                    let label = categories.get(at).map_or("", String::as_str);
                    undecided.push(format!("{name} {label} {}", text_of(Some(raw))));
                }
                values.push(value.filter(|_| held || !self.sourced));
            }
            series.push(Series { name, values });
        }
        self.keep_open(&undecided);
        if !self.sourced {
            undecided.clear();
        }
        self.deck
            .places
            .push((slide, "chart".into(), cited.to_vec()));
        let kind = text_of(map.get("kind").or_else(|| map.get("type")));
        Ok(Chart {
            kind: match kind.as_str() {
                "line" => ChartKind::Line,
                _ => ChartKind::Bar,
            },
            title,
            categories,
            series,
            sources,
            undecided,
        })
    }
}

fn number(value: &Value) -> Result<Option<f64>, ToolError> {
    match value {
        Value::Null => Ok(None),
        Value::Number(number) => Ok(number.as_f64()),
        other => {
            let text = text_of(Some(other));
            let plain: String = text.chars().filter(|c| *c != ',').collect();
            plain
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| ToolError::tool(format!("The chart value '{text}' is not a number.")))
        }
    }
}

#[cfg(test)]
#[path = "deck_tests.rs"]
mod tests;
