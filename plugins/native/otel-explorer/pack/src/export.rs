//! Writes a copy without secrets, in the form that other OpenTelemetry tools read.

use lattice_pack_sdk::{Host, Outcome, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};

use crate::filter::{Filter, FilterInput};
use crate::input::{Reader, Source};
use crate::mask::Masked;
use crate::model::{Data, Item, Origin, Point, TraceId};
use crate::out::{Lines, MOST};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    filter: FilterInput,
    signals: Vec<Signal>,
    trace: Option<String>,
    name: String,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            filter: FilterInput::default(),
            signals: vec![Signal::Traces, Signal::Logs, Signal::Metrics],
            trace: None,
            name: "telemetry".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Signal {
    Traces,
    Logs,
    Metrics,
}

#[derive(Serialize)]
struct Output<'a> {
    sources: &'a [Source],
    masked: Vec<Masked>,
    items: u64,
    bytes: u64,
}

pub fn export(host: &dyn Host, request: &Request, input: &Input) -> PackResult<Outcome> {
    let trace = match &input.trace {
        None => None,
        Some(text) => Some(
            TraceId::parse(text)
                .ok_or_else(|| PackError::invalid("this is not an id").at("/trace"))?,
        ),
    };
    let mut reader = Reader::new(host, request)?;
    let filter = input.filter.ready(reader.clock)?;
    let mut lines = Lines::new(MOST);
    reader.read(&mut |_, origin, mut item| {
        if wanted(&mut item, origin, input, &filter, trace) {
            lines.add(origin, &item)?;
        }
        Ok(())
    })?;
    lines.end_line()?;
    let mut outcome = Outcome::of(&Output {
        masked: reader.masked(),
        sources: &reader.sources,
        items: lines.items,
        bytes: lines.written,
    })?;
    outcome.files.push(lines.finish(&file_name(&input.name))?);
    Ok(outcome)
}

/// Takes the points that are not wanted out of a metric.
fn wanted(
    item: &mut Item,
    origin: &Origin,
    input: &Input,
    filter: &Filter,
    trace: Option<TraceId>,
) -> bool {
    match item {
        Item::Span(span) => {
            input.signals.contains(&Signal::Traces)
                && trace.is_none_or(|trace| trace == span.trace)
                && filter.in_time(span.start)
                && filter.fits(origin, &span.attributes)
        }
        Item::Log(log) => {
            input.signals.contains(&Signal::Logs)
                && trace.is_none_or(|trace| trace == log.trace)
                && filter.in_time(log.when())
                && filter.fits(origin, &log.attributes)
        }
        Item::Metric(metric) => {
            fn keep<T>(points: &mut Vec<Point<T>>, origin: &Origin, filter: &Filter) {
                points.retain(|point| {
                    filter.in_time(point.time) && filter.fits(origin, &point.attributes)
                });
            }
            if trace.is_some() || !input.signals.contains(&Signal::Metrics) {
                return false;
            }
            match &mut metric.data {
                Data::Gauge(points) | Data::Sum { points, .. } => keep(points, origin, filter),
                Data::Histogram(points, _) => keep(points, origin, filter),
                Data::Exponential(points, _) => keep(points, origin, filter),
                Data::Summary(points) => keep(points, origin, filter),
            }
            metric.data.points() > 0
        }
    }
}

/// A plain file name on every system.
pub fn file_name(stem: &str) -> String {
    let clean: String = stem
        .chars()
        .map(|letter| {
            if letter.is_control() || r#"/\:*?"<>|"#.contains(letter) {
                '_'
            } else {
                letter
            }
        })
        .take(60)
        .collect();
    let clean = clean.trim_matches(['.', ' ']);
    let stem = if clean.is_empty() { "telemetry" } else { clean };
    let name = format!("{stem}.otlp.jsonl");
    if lattice_pack_sdk::wire::is_plain_file_name(&name) {
        name
    } else {
        format!("_{name}")
    }
}
