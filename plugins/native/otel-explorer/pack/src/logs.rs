//! Searches log records.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use lattice_pack_sdk::{Host, Outcome, PackError, PackResult, Request};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::bars::{Add, Bars, Shown};
use crate::clock::utc;
use crate::filter::FilterInput;
use crate::input::{Place, Reader, Source};
use crate::level;
use crate::mask::Masked;
use crate::model::{find, Item, Log, Origin, SpanId, TraceId};
use crate::shape;
use crate::text::{first_line, short};
use crate::waterfall::brief;

/// Rows that are kept to sort them.
const MOST: usize = 10_000;
const MOST_SHAPES: usize = 20_000;
const MOST_VALUES: usize = 10_000;
/// All rows together, as letters.
const ROOM: usize = 4 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    filter: FilterInput,
    text: String,
    regex: bool,
    match_case: bool,
    level: Option<String>,
    trace: Option<String>,
    span: Option<String>,
    order: Order,
    skip: usize,
    limit: usize,
    bars: usize,
    patterns: usize,
    facets: Vec<String>,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            filter: FilterInput::default(),
            text: String::new(),
            regex: false,
            match_case: false,
            level: None,
            trace: None,
            span: None,
            order: Order::Newest,
            skip: 0,
            limit: 100,
            bars: 60,
            patterns: 20,
            facets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Order {
    Newest,
    Oldest,
}

#[derive(Serialize)]
struct Output<'a> {
    sources: &'a [Source],
    masked: Vec<Masked>,
    records: u64,
    matching: u64,
    items: Vec<Row>,
    /// True when fewer rows than wanted fit into the answer.
    cut: bool,
    levels: BTreeMap<&'static str, u64>,
    services: Vec<Share>,
    facets: Vec<Facet>,
    patterns: Vec<Pattern>,
    over_time: Shown<Levels>,
}

#[derive(Serialize)]
struct Row {
    time: Option<String>,
    level: &'static str,
    service: String,
    logger: String,
    message: String,
    attributes: Map<String, Value>,
    #[serde(skip_serializing_if = "String::is_empty")]
    trace: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    span: String,
    file: String,
    line: u64,
}

#[derive(Serialize)]
struct Share {
    value: String,
    count: u64,
}

#[derive(Serialize)]
struct Facet {
    name: String,
    values: Vec<Share>,
    /// Records that have it.
    records: u64,
}

#[derive(Serialize)]
struct Pattern {
    shape: String,
    level: &'static str,
    count: u64,
    first: Option<String>,
    last: Option<String>,
    example: String,
}

#[derive(Default, Serialize)]
struct Levels {
    count: u64,
    warnings: u64,
    errors: u64,
}

impl Add for Levels {
    fn add(&mut self, other: Self) {
        self.count += other.count;
        self.warnings += other.warnings;
        self.errors += other.errors;
    }
}

struct Shape {
    count: u64,
    first: u64,
    last: u64,
    example: String,
}

/// Which records are wanted.
struct Wanted {
    text: Option<Regex>,
    level: u8,
    trace: Option<TraceId>,
    span: Option<SpanId>,
}

impl Wanted {
    fn new(input: &Input) -> PackResult<Self> {
        let text = if input.text.is_empty() {
            None
        } else {
            let form = if input.regex {
                input.text.clone()
            } else {
                regex::escape(&input.text)
            };
            let built = RegexBuilder::new(&form)
                .case_insensitive(!input.match_case)
                .size_limit(4 << 20)
                .multi_line(true)
                .build();
            Some(built.map_err(|error| {
                PackError::invalid(format!("this is not a regular expression: {error}")).at("/text")
            })?)
        };
        let id = |field: &str| PackError::invalid("this is not an id").at(format!("/{field}"));
        Ok(Self {
            text,
            level: match &input.level {
                None => 0,
                Some(name) => level::from_name(name)
                    .ok_or_else(|| PackError::invalid("this is not a level").at("/level"))?,
            },
            trace: match &input.trace {
                None => None,
                Some(text) => Some(TraceId::parse(text).ok_or_else(|| id("trace"))?),
            },
            span: match &input.span {
                None => None,
                Some(text) => Some(SpanId::parse(text).ok_or_else(|| id("span"))?),
            },
        })
    }

    fn fits(&self, log: &Log, body: &str) -> bool {
        log.severity >= self.level
            && self.trace.is_none_or(|trace| trace == log.trace)
            && self.span.is_none_or(|span| span == log.span)
            && self.text.as_ref().is_none_or(|text| {
                text.is_match(body)
                    || log
                        .attributes
                        .iter()
                        .any(|(_, value)| text.is_match(&value.to_string()))
            })
    }
}

/// A row and when it was, for the heap.
struct Kept {
    key: (u64, u64),
    place: Place,
    row: Row,
}

impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Kept {}

impl PartialOrd for Kept {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Kept {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key.cmp(&other.key)
    }
}

/// The first or the last rows.
struct Best {
    newest: bool,
    most: usize,
    heap: BinaryHeap<Kept>,
}

impl Best {
    /// Bigger keys go first out of the heap, so the newest ones are turned round.
    fn key(&self, time: u64, number: u64) -> (u64, u64) {
        if self.newest {
            (u64::MAX - time, u64::MAX - number)
        } else {
            (time, number)
        }
    }

    fn wants(&self, key: (u64, u64)) -> bool {
        self.heap.len() < self.most || self.heap.peek().is_some_and(|worst| key < worst.key)
    }

    fn add(&mut self, kept: Kept) {
        if self.heap.len() >= self.most {
            self.heap.pop();
        }
        self.heap.push(kept);
    }
}

#[derive(Default)]
struct Values {
    counts: HashMap<String, u64>,
    records: u64,
}

impl Values {
    fn add(&mut self, value: String) {
        self.records += 1;
        if let Some(count) = self.counts.get_mut(&value) {
            *count += 1;
        } else if self.counts.len() < MOST_VALUES {
            self.counts.insert(value, 1);
        }
    }

    fn show(self, most: usize) -> Vec<Share> {
        let mut values: Vec<Share> = self
            .counts
            .into_iter()
            .map(|(value, count)| Share { value, count })
            .collect();
        values.sort_by(|one, other| {
            (Reverse(one.count), &one.value).cmp(&(Reverse(other.count), &other.value))
        });
        values.truncate(most);
        values
    }
}

pub fn logs(host: &dyn Host, request: &Request, input: &Input) -> PackResult<Outcome> {
    let most = input.skip.saturating_add(input.limit);
    if most > MOST {
        return Err(PackError::invalid(
            "only the first 10,000 rows can be shown; choose a shorter time with `filter`",
        )
        .at("/skip"));
    }
    let wanted = Wanted::new(input)?;
    let mut reader = Reader::new(host, request)?;
    let filter = input.filter.ready(reader.clock)?;
    let mut best = Best {
        newest: input.order == Order::Newest,
        most,
        heap: BinaryHeap::new(),
    };
    let (mut records, mut matching) = (0, 0);
    let mut levels: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut services = Values::default();
    let mut facets: Vec<Values> = input.facets.iter().map(|_| Values::default()).collect();
    let mut shapes: HashMap<(u8, String), Shape> = HashMap::new();
    let mut bars = Bars::new(input.bars, request.utc_offset_minutes);
    let mut before = (0, 0);
    reader.read(&mut |place, origin, item| {
        let Item::Log(log) = item else {
            return Ok(());
        };
        records += 1;
        // WHY: a line without a time belongs to the time of the line before it.
        if log.when() > 0 || before.0 != place.file {
            before = (place.file, log.when());
        }
        let time = before.1;
        if !filter.in_time(time) || !filter.fits(origin, &log.attributes) {
            return Ok(());
        }
        let body = log.body.to_string();
        if !wanted.fits(&log, &body) {
            return Ok(());
        }
        matching += 1;
        *levels.entry(log.level()).or_default() += 1;
        services.add(origin.service().to_string());
        for (name, values) in input.facets.iter().zip(&mut facets) {
            let names = [name.as_str()];
            if let Some(value) =
                find(&log.attributes, &names).or_else(|| find(&origin.resource, &names))
            {
                values.add(short(&value.to_string(), 200));
            }
        }
        bars.add(
            time,
            Levels {
                count: 1,
                warnings: u64::from((13..17).contains(&log.severity)),
                errors: u64::from(log.severity >= 17),
            },
        );
        if input.patterns > 0 {
            let line = first_line(&body);
            let key = (log.severity, shape::of(line));
            if let Some(shape) = shapes.get_mut(&key) {
                shape.count += 1;
                shape.first = shape.first.min(time);
                shape.last = shape.last.max(time);
            } else if shapes.len() < MOST_SHAPES {
                shapes.insert(
                    key,
                    Shape {
                        count: 1,
                        first: time,
                        last: time,
                        example: short(line, 300),
                    },
                );
            }
        }
        let key = best.key(time, matching);
        if best.wants(key) {
            best.add(Kept {
                key,
                place,
                row: row(origin, &log, &body),
            });
        }
        Ok(())
    })?;
    let mut items = Vec::new();
    let mut room = ROOM;
    let mut cut = false;
    for kept in best.heap.into_sorted_vec().into_iter().skip(input.skip) {
        let mut row = kept.row;
        let size =
            row.message.len() + Value::Object(row.attributes.clone()).to_string().len() + 200;
        if size > room {
            cut = true;
            break;
        }
        room -= size;
        row.line = kept.place.line;
        row.file = reader
            .sources
            .get(kept.place.file as usize)
            .map(|source| source.file.clone())
            .unwrap_or_default();
        items.push(row);
    }
    Outcome::of(&Output {
        masked: reader.masked(),
        sources: &reader.sources,
        records,
        matching,
        items,
        cut,
        levels,
        services: services.show(50),
        facets: input
            .facets
            .iter()
            .zip(facets)
            .map(|(name, values)| Facet {
                name: name.clone(),
                records: values.records,
                values: values.show(30),
            })
            .collect(),
        patterns: patterns(shapes, input.patterns),
        over_time: bars.show(),
    })
}

fn row(origin: &Origin, log: &Log, body: &str) -> Row {
    Row {
        time: utc(log.when()),
        level: log.level(),
        service: origin.service().to_string(),
        logger: origin.scope.name.clone(),
        message: short(body, 8_000),
        attributes: brief(&log.attributes, 4_000),
        trace: if log.trace.is_none() {
            String::new()
        } else {
            log.trace.to_string()
        },
        span: if log.span.is_none() {
            String::new()
        } else {
            log.span.to_string()
        },
        file: String::new(),
        line: 0,
    }
}

fn patterns(shapes: HashMap<(u8, String), Shape>, most: usize) -> Vec<Pattern> {
    let mut patterns: Vec<_> = shapes.into_iter().collect();
    patterns.sort_by(|(one_key, one), (other_key, other)| {
        (Reverse(one.count), one_key).cmp(&(Reverse(other.count), other_key))
    });
    patterns
        .into_iter()
        .take(most)
        .map(|((severity, shape), counted)| Pattern {
            shape,
            level: crate::model::level(severity),
            count: counted.count,
            first: utc(counted.first),
            last: utc(counted.last),
            example: counted.example,
        })
        .collect()
}
