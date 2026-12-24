//! Lists traces, and how long each operation takes.

use std::collections::{BTreeMap, HashMap, HashSet};

use lattice_pack_sdk::{ErrorCode, Host, Outcome, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};

use crate::bars::{Add, Bars, Shown};
use crate::clock::{millis, utc};
use crate::filter::FilterInput;
use crate::input::{Reader, Source};
use crate::mask::Masked;
use crate::model::{Item, Span};
use crate::names::{quantile, Names};

/// So many spans fit into the memory of the pack.
const MOST: usize = 2_000_000;
const HOUR: u64 = 3_600_000_000_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    filter: FilterInput,
    /// Part of the name of a span.
    name: String,
    failed: bool,
    min_ms: f64,
    order: Order,
    skip: usize,
    limit: usize,
    operations: usize,
    bars: usize,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            filter: FilterInput::default(),
            name: String::new(),
            failed: false,
            min_ms: 0.0,
            order: Order::Slowest,
            skip: 0,
            limit: 50,
            operations: 50,
            bars: 60,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Order {
    Slowest,
    Newest,
    Oldest,
    Failed,
    Spans,
}

#[derive(Serialize)]
struct Output<'a> {
    sources: &'a [Source],
    masked: Vec<Masked>,
    spans: usize,
    /// Spans that are in the files more than once.
    repeated: usize,
    traces: usize,
    matching: usize,
    items: Vec<TraceItem>,
    operations: Vec<Operation>,
    calls: Vec<CallsBetween>,
    over_time: Shown<Counts>,
}

#[derive(Serialize)]
struct TraceItem {
    trace: String,
    /// The first span: what the trace is about.
    name: String,
    service: String,
    start: Option<String>,
    ms: f64,
    spans: usize,
    failed: usize,
    services: Vec<String>,
    /// False when the span that everything started with is missing.
    complete: bool,
}

#[derive(Serialize)]
struct Operation {
    service: String,
    name: String,
    kind: &'static str,
    calls: usize,
    failed: usize,
    total_ms: f64,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
}

#[derive(Serialize)]
struct CallsBetween {
    from: String,
    to: String,
    calls: usize,
    failed: usize,
    p95_ms: f64,
}

#[derive(Default, Serialize)]
struct Counts {
    traces: u64,
    failed: u64,
}

impl Add for Counts {
    fn add(&mut self, other: Self) {
        self.traces += other.traces;
        self.failed += other.failed;
    }
}

const FAILED: u8 = 8;
const HIT: u8 = 16;

/// What is kept of a span.
#[derive(Clone, Copy, PartialEq)]
struct Row {
    trace: u128,
    id: u64,
    parent: u64,
    start: u64,
    duration: u64,
    service: u32,
    name: u32,
    /// The kind in the lowest three bits.
    flags: u8,
}

/// All spans of the files in little memory, sorted by trace.
pub struct Table {
    rows: Vec<Row>,
    names: Names,
    repeated: usize,
}

impl Table {
    pub fn read(
        reader: &mut Reader<'_>,
        near: &dyn Fn(u64) -> bool,
        hit: &dyn Fn(&crate::model::Origin, &Span) -> bool,
    ) -> PackResult<Self> {
        let mut rows = Vec::new();
        let mut names = Names::default();
        reader.read(&mut |_, origin, item| {
            let Item::Span(span) = item else {
                return Ok(());
            };
            if !near(span.start) {
                return Ok(());
            }
            if rows.len() >= MOST {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    "there are more than 2,000,000 spans; choose a shorter time with `filter`",
                )
                .at("/filter"));
            }
            let mut flags = span.kind & 7;
            if span.failed() {
                flags |= FAILED;
            }
            if hit(origin, &span) {
                flags |= HIT;
            }
            rows.push(Row {
                trace: span.trace.0,
                id: span.id.0,
                parent: span.parent.0,
                start: span.start,
                duration: span.duration(),
                service: names.number(origin.service()),
                name: names.number(&span.name),
                flags,
            });
            Ok(())
        })?;
        rows.sort_unstable_by_key(|row| (row.trace, row.id, row.start, row.duration, row.name));
        let all = rows.len();
        rows.dedup();
        Ok(Self {
            repeated: all - rows.len(),
            rows,
            names,
        })
    }

    fn traces(&self) -> impl Iterator<Item = &[Row]> {
        self.rows.chunk_by(|one, other| one.trace == other.trace)
    }

    /// The trace to look at when none is named: the longest one that failed, or the longest.
    pub fn most_telling(&self) -> Option<u128> {
        self.traces()
            .map(Whole::of)
            .max_by_key(|trace| (trace.failed > 0, trace.end - trace.start))
            .map(|trace| trace.rows[0].trace)
    }
}

/// A trace and its first span.
struct Whole<'t> {
    rows: &'t [Row],
    first: Row,
    start: u64,
    end: u64,
    failed: usize,
    complete: bool,
}

impl<'t> Whole<'t> {
    fn of(rows: &'t [Row]) -> Self {
        let lost = |row: &&Row| find(rows, row.parent).is_none();
        let root = rows
            .iter()
            .filter(|row| row.parent == 0)
            .min_by_key(|row| row.start);
        let first = root
            .or_else(|| rows.iter().filter(lost).min_by_key(|row| row.start))
            .or_else(|| rows.iter().min_by_key(|row| row.start));
        Self {
            rows,
            first: first.copied().unwrap_or(rows[0]),
            start: rows.iter().map(|row| row.start).min().unwrap_or(0),
            end: rows
                .iter()
                .map(|row| row.start.saturating_add(row.duration))
                .max()
                .unwrap_or(0),
            failed: rows.iter().filter(|row| row.flags & FAILED != 0).count(),
            complete: root.is_some(),
        }
    }
}

fn find(rows: &[Row], id: u64) -> Option<&Row> {
    if id == 0 {
        return None;
    }
    let place = rows.partition_point(|row| row.id < id);
    rows.get(place).filter(|row| row.id == id)
}

fn kind_name(flags: u8) -> &'static str {
    Span {
        kind: flags & 7,
        ..Span::default()
    }
    .kind_name()
}

pub fn traces(host: &dyn Host, request: &Request, input: &Input) -> PackResult<Outcome> {
    let mut reader = Reader::new(host, request)?;
    let filter = input.filter.ready(reader.clock)?;
    let name = input.name.to_lowercase();
    let table = Table::read(
        &mut reader,
        // WHY: the other spans of a trace start shortly before or after its first one.
        &|time| time >= filter.from.saturating_sub(HOUR) && time < filter.to.saturating_add(HOUR),
        &|origin, span| {
            filter.fits(origin, &span.attributes)
                && (name.is_empty() || span.name.to_lowercase().contains(&name))
        },
    )?;
    let mut over_time = Bars::new(input.bars, request.utc_offset_minutes);
    let mut chosen: Vec<Whole<'_>> = Vec::new();
    let mut count = 0;
    let least = (input.min_ms.max(0.0) * 1e6) as u64;
    for rows in table.traces() {
        let trace = Whole::of(rows);
        if !filter.in_time(trace.start) {
            continue;
        }
        count += 1;
        let fits = trace.end - trace.start >= least
            && (!input.failed || trace.failed > 0)
            && rows.iter().any(|row| row.flags & HIT != 0);
        if fits {
            over_time.add(
                trace.start,
                Counts {
                    traces: 1,
                    failed: u64::from(trace.failed > 0),
                },
            );
            chosen.push(trace);
        }
    }
    let operations = operations(&table, &chosen, input.operations);
    let calls = calls(&table, &chosen);
    match input.order {
        Order::Slowest => {
            chosen.sort_by_key(|trace| std::cmp::Reverse(trace.end - trace.start));
        }
        Order::Newest => chosen.sort_by_key(|trace| std::cmp::Reverse(trace.start)),
        Order::Oldest => chosen.sort_by_key(|trace| trace.start),
        Order::Failed => {
            chosen.sort_by_key(|trace| std::cmp::Reverse((trace.failed, trace.end - trace.start)))
        }
        Order::Spans => chosen.sort_by_key(|trace| std::cmp::Reverse(trace.rows.len())),
    }
    let items = chosen
        .iter()
        .skip(input.skip)
        .take(input.limit)
        .map(|trace| item(&table, trace))
        .collect();
    Outcome::of(&Output {
        masked: reader.masked(),
        sources: &reader.sources,
        spans: table.rows.len(),
        repeated: table.repeated,
        traces: count,
        matching: chosen.len(),
        items,
        operations,
        calls,
        over_time: over_time.show(),
    })
}

fn item(table: &Table, trace: &Whole<'_>) -> TraceItem {
    let mut seen = HashSet::new();
    let mut services: Vec<&Row> = trace
        .rows
        .iter()
        .filter(|row| seen.insert(row.service))
        .collect();
    services.sort_by_key(|row| table.names.name(row.service));
    TraceItem {
        trace: crate::model::TraceId(trace.first.trace).to_string(),
        name: table.names.name(trace.first.name).to_string(),
        service: table.names.name(trace.first.service).to_string(),
        start: utc(trace.start),
        ms: millis(trace.end - trace.start),
        spans: trace.rows.len(),
        failed: trace.failed,
        services: services
            .iter()
            .map(|row| table.names.name(row.service).to_string())
            .take(30)
            .collect(),
        complete: trace.complete,
    }
}

/// Durations and failures under a key.
#[derive(Default)]
struct Times {
    durations: Vec<u64>,
    failed: usize,
}

impl Times {
    fn take(&mut self, row: &Row) {
        self.durations.push(row.duration);
        self.failed += usize::from(row.flags & FAILED != 0);
    }
}

fn operations(table: &Table, traces: &[Whole<'_>], most: usize) -> Vec<Operation> {
    let mut found: HashMap<(u32, u32, u8), Times> = HashMap::new();
    for row in traces.iter().flat_map(|trace| trace.rows) {
        let key = (row.service, row.name, row.flags & 7);
        found.entry(key).or_default().take(row);
    }
    let mut operations: Vec<_> = found
        .into_iter()
        .map(|((service, name, kind), mut times)| {
            times.durations.sort_unstable();
            let sorted = &times.durations;
            let total: u128 = sorted.iter().map(|time| u128::from(*time)).sum();
            Operation {
                service: table.names.name(service).to_string(),
                name: table.names.name(name).to_string(),
                kind: kind_name(kind),
                calls: sorted.len(),
                failed: times.failed,
                total_ms: millis(u64::try_from(total).unwrap_or(u64::MAX)),
                p50_ms: millis(quantile(sorted, 0.5)),
                p95_ms: millis(quantile(sorted, 0.95)),
                p99_ms: millis(quantile(sorted, 0.99)),
                max_ms: millis(sorted.last().copied().unwrap_or(0)),
            }
        })
        .collect();
    operations.sort_by(|one, other| {
        other
            .total_ms
            .total_cmp(&one.total_ms)
            .then_with(|| (&one.service, &one.name).cmp(&(&other.service, &other.name)))
    });
    operations.truncate(most);
    operations
}

/// Which service calls which.
fn calls(table: &Table, traces: &[Whole<'_>]) -> Vec<CallsBetween> {
    let mut found: BTreeMap<(u32, u32), Times> = BTreeMap::new();
    for trace in traces {
        for row in trace.rows {
            let Some(parent) = find(trace.rows, row.parent) else {
                continue;
            };
            if parent.service != row.service {
                found
                    .entry((parent.service, row.service))
                    .or_default()
                    .take(row);
            }
        }
    }
    let mut calls: Vec<_> = found
        .into_iter()
        .map(|((from, to), mut times)| {
            times.durations.sort_unstable();
            CallsBetween {
                from: table.names.name(from).to_string(),
                to: table.names.name(to).to_string(),
                calls: times.durations.len(),
                failed: times.failed,
                p95_ms: millis(quantile(&times.durations, 0.95)),
            }
        })
        .collect();
    calls.sort_by(|one, other| {
        (other.calls, &one.from, &one.to).cmp(&(one.calls, &other.from, &other.to))
    });
    calls.truncate(200);
    calls
}
