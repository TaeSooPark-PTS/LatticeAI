//! Shows one trace: who called whom, when, and what the end waited for.

use std::collections::HashSet;

use lattice_pack_sdk::{
    Bytes, Content, ErrorCode, Host, Outcome, OutputFile, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::clock::{millis, utc};
use crate::input::{Reader, Source};
use crate::mask::Masked;
use crate::model::{find, object, text_of, Any, Attributes, Item, Span, TraceId};
use crate::names::Names;
use crate::picture;
use crate::source::{Link, Links};
use crate::stack;
use crate::text::short;
use crate::traces::Table;
use crate::tree::{grow, Tree};

/// Spans of one trace that are kept.
const MOST: usize = 50_000;
const MOST_LOGS: usize = 500;
/// Attributes of all spans together, as letters.
const DETAILS: usize = 3 * 1024 * 1024;
const DRAWN: usize = 400;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    trace: Option<String>,
    limit: usize,
    logs: bool,
    picture: bool,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            trace: None,
            limit: 1_000,
            logs: true,
            picture: true,
        }
    }
}

#[derive(Serialize)]
struct Output<'a> {
    sources: &'a [Source],
    masked: Vec<Masked>,
    trace: String,
    start: Option<String>,
    ms: f64,
    span_count: usize,
    failed: usize,
    services: Vec<ServiceTime>,
    /// In the order of the tree, every parent before its children.
    spans: Vec<SpanItem>,
    /// What the end of the longest first span waited for, from the start on.
    critical_path: Vec<PathPart>,
    problems: Problems,
    logs: Vec<LogItem>,
    /// False when the graph could not be asked for source code.
    source_links: bool,
}

#[derive(Serialize)]
struct ServiceTime {
    name: String,
    spans: usize,
    failed: usize,
    self_ms: f64,
    critical_ms: f64,
}

#[derive(Serialize)]
struct SpanItem {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    depth: usize,
    name: String,
    service: String,
    kind: &'static str,
    start_ms: f64,
    ms: f64,
    self_ms: f64,
    critical_ms: f64,
    failed: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    message: String,
    /// Children that are not shown.
    #[serde(skip_serializing_if = "is_zero")]
    hidden: usize,
    attributes: Map<String, Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    events: Vec<EventItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    links: Vec<LinkItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Link>,
}

#[derive(Serialize)]
struct EventItem {
    at_ms: f64,
    name: String,
    attributes: Map<String, Value>,
}

#[derive(Serialize)]
struct LinkItem {
    trace: String,
    span: String,
}

#[derive(Serialize)]
struct PathPart {
    span: String,
    from_ms: f64,
    to_ms: f64,
}

#[derive(Serialize)]
struct Problems {
    /// Spans whose parent is not in the files.
    missing_parents: usize,
    /// Spans that are their own ancestor.
    circles: usize,
    /// Spans that are in the files more than once.
    repeated: usize,
    /// Spans that start before the span of another service that called them, by so much at most.
    /// The clocks of the two computers differ.
    clock_skew_ms: f64,
    /// Spans that are not in the list, since there are too many.
    not_shown: usize,
    /// Spans whose attributes are not in the list.
    without_details: usize,
}

#[derive(Serialize)]
struct LogItem {
    at_ms: f64,
    level: &'static str,
    service: String,
    span: String,
    message: String,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

/// Everything about one trace.
struct Found {
    spans: Vec<(u32, Span)>,
    logs: Vec<(u64, LogItem)>,
    names: Names,
}

pub fn waterfall(host: &dyn Host, request: &Request, input: &Input) -> PackResult<Outcome> {
    let mut reader = Reader::new(host, request)?;
    let wanted = match &input.trace {
        Some(text) => TraceId::parse(text).ok_or_else(|| {
            PackError::invalid("a trace id has 32 hexadecimal digits").at("/trace")
        })?,
        None => {
            reader = reader.rounds(2);
            let table = Table::read(&mut reader, &|_| true, &|_, _| true)?;
            table.most_telling().map(TraceId).ok_or_else(|| {
                PackError::new(ErrorCode::NotFound, "there are no traces in the files")
            })?
        }
    };
    let mut found = collect(&mut reader, wanted, input.logs)?;
    if found.spans.is_empty() {
        return Err(
            PackError::new(ErrorCode::NotFound, "this trace is not in the files").at("/trace"),
        );
    }
    found
        .spans
        .sort_by_key(|(_, span)| (span.start, u64::MAX - span.end));
    let all = found.spans.len();
    let mut seen = HashSet::new();
    found
        .spans
        .retain(|(_, span)| seen.insert((span.id, span.start, span.end)));
    let repeated = all - found.spans.len();
    let (services, spans): (Vec<u32>, Vec<Span>) = found.spans.into_iter().unzip();
    let tree = grow(&spans);
    let start = spans.first().map_or(0, |span| span.start);
    let end = spans
        .iter()
        .map(|span| span.end)
        .max()
        .unwrap_or(start)
        .max(start);
    let shown = choose(&spans, &tree, input.limit.max(1));
    let mut links = Links::new(host);
    let mut room = DETAILS;
    let mut without_details = 0;
    let mut items = Vec::with_capacity(shown.len());
    let visible: HashSet<usize> = shown.iter().copied().collect();
    for place in &shown {
        let mut item = item(&spans, &tree, *place, start);
        item.service = found.names.name(services[*place]).to_string();
        item.hidden = tree.nodes[*place]
            .children
            .iter()
            .filter(|child| !visible.contains(child))
            .count();
        if room > 0 {
            details(&mut item, &spans[*place], start);
            room = room.saturating_sub(size(&item));
        } else {
            without_details += 1;
        }
        item.source = code(&spans[*place], &mut links);
        items.push(item);
    }
    let title = format!(
        "{} · {} ms",
        spans.first().map_or("", |span| span.name.as_str()),
        millis(end - start)
    );
    let mut outcome = Outcome::of(&Output {
        masked: reader.masked(),
        sources: &reader.sources,
        trace: wanted.to_string(),
        start: utc(start),
        ms: millis(end - start),
        span_count: spans.len(),
        failed: spans.iter().filter(|span| span.failed()).count(),
        services: service_times(&spans, &services, &tree, &found.names),
        critical_path: tree
            .path
            .iter()
            .take(1_000)
            .map(|(place, from, to)| PathPart {
                span: spans[*place].id.to_string(),
                from_ms: millis(from - start.min(*from)),
                to_ms: millis(to - start.min(*to)),
            })
            .collect(),
        problems: Problems {
            missing_parents: tree.orphans,
            circles: tree.circles,
            repeated,
            clock_skew_ms: millis(skew(&spans, &services, &tree)),
            not_shown: spans.len() - items.len(),
            without_details,
        },
        spans: items,
        logs: logs(found.logs, start),
        source_links: links.available(),
    })?;
    if input.picture {
        let svg = draw(
            &title,
            end - start,
            &shown,
            &spans,
            &services,
            &tree,
            &found.names,
        );
        outcome.files.push(OutputFile {
            name: "waterfall.svg".into(),
            media_type: "image/svg+xml".into(),
            content: Content::Inline(Bytes(svg.into_bytes())),
        });
    }
    Ok(outcome)
}

fn collect(reader: &mut Reader<'_>, wanted: TraceId, with_logs: bool) -> PackResult<Found> {
    let mut found = Found {
        spans: Vec::new(),
        logs: Vec::new(),
        names: Names::default(),
    };
    reader.read(&mut |_, origin, item| {
        match item {
            Item::Span(span) if span.trace == wanted => {
                if found.spans.len() >= MOST {
                    return Err(PackError::new(
                        ErrorCode::LimitExceeded,
                        "this trace has more than 50,000 spans",
                    ));
                }
                found
                    .spans
                    .push((found.names.number(origin.service()), span));
            }
            Item::Log(log)
                if with_logs && log.trace == wanted && found.logs.len() < MOST_LOGS * 4 =>
            {
                found.logs.push((
                    log.when(),
                    LogItem {
                        at_ms: 0.0,
                        level: log.level(),
                        service: origin.service().to_string(),
                        span: log.span.to_string(),
                        message: short(&log.body.to_string(), 2_000),
                    },
                ));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(found)
}

fn logs(mut logs: Vec<(u64, LogItem)>, start: u64) -> Vec<LogItem> {
    logs.sort_by_key(|(time, _)| *time);
    logs.truncate(MOST_LOGS);
    logs.into_iter()
        .map(|(time, mut log)| {
            log.at_ms = (time as f64 - start as f64) / 1e6;
            log.at_ms = (log.at_ms * 1e3).round() / 1e3;
            log
        })
        .collect()
}

/// The spans that are shown: when there are too many, those that failed, that the end waited for
/// and that took long, together with everything above them.
fn choose(spans: &[Span], tree: &Tree, limit: usize) -> Vec<usize> {
    if spans.len() <= limit {
        return tree.order.clone();
    }
    let mut ranked: Vec<usize> = (0..spans.len()).collect();
    ranked.sort_by_key(|place| {
        let telling = spans[*place].failed() || tree.nodes[*place].critical > 0;
        std::cmp::Reverse((telling, spans[*place].duration()))
    });
    let mut kept = HashSet::new();
    for place in ranked {
        let mut above = Vec::new();
        let mut next = Some(place);
        while let Some(place) = next.filter(|place| !kept.contains(place)) {
            above.push(place);
            next = tree.nodes[place].parent;
        }
        if kept.len() + above.len() <= limit {
            kept.extend(above);
        }
        if kept.len() == limit {
            break;
        }
    }
    let mut shown: Vec<usize> = tree.order.clone();
    shown.retain(|place| kept.contains(place));
    shown
}

fn item(spans: &[Span], tree: &Tree, place: usize, start: u64) -> SpanItem {
    let (span, node) = (&spans[place], &tree.nodes[place]);
    SpanItem {
        id: span.id.to_string(),
        parent: (!span.parent.is_none()).then(|| span.parent.to_string()),
        depth: node.depth,
        name: short(&span.name, 500),
        service: String::new(),
        kind: span.kind_name(),
        start_ms: millis(span.start - start),
        ms: millis(span.duration()),
        self_ms: millis(node.alone),
        critical_ms: millis(node.critical),
        failed: span.failed(),
        message: short(&span.status_message, 1_000),
        hidden: 0,
        attributes: Map::new(),
        events: Vec::new(),
        links: Vec::new(),
        source: None,
    }
}

/// Attributes with long texts cut.
pub fn brief(attributes: &Attributes, most: usize) -> Map<String, Value> {
    let cut: Attributes = attributes
        .iter()
        .take(64)
        .map(|(name, value)| {
            let value = match value {
                Any::Text(text) => Any::Text(short(text, most)),
                Any::List(_) | Any::Map(_) => {
                    let text = value.to_string();
                    if text.len() > most {
                        Any::Text(short(&text, most))
                    } else {
                        value.clone()
                    }
                }
                other => other.clone(),
            };
            (short(name, 200), value)
        })
        .collect();
    object(&cut)
}

fn details(item: &mut SpanItem, span: &Span, start: u64) {
    item.attributes = brief(&span.attributes, 2_000);
    item.events = span
        .events
        .iter()
        .take(20)
        .map(|event| EventItem {
            at_ms: millis(event.time.saturating_sub(start)),
            name: short(&event.name, 500),
            attributes: brief(&event.attributes, 6_000),
        })
        .collect();
    item.links = span
        .links
        .iter()
        .take(20)
        .map(|link| LinkItem {
            trace: link.trace.to_string(),
            span: link.span.to_string(),
        })
        .collect();
}

fn size(item: &SpanItem) -> usize {
    let map = |fields: &Map<String, Value>| {
        fields
            .iter()
            .map(|(name, value)| name.len() + value.to_string().len() + 6)
            .sum::<usize>()
    };
    map(&item.attributes)
        + item
            .events
            .iter()
            .map(|event| map(&event.attributes) + 80)
            .sum::<usize>()
}

/// Where the code of a span is: as it says itself, or where its error came from.
fn code(span: &Span, links: &mut Links<'_>) -> Option<Link> {
    let attributes = &span.attributes;
    let line = find(attributes, &["code.line.number", "code.lineno"]).and_then(Any::whole);
    if let Some(file) = text_of(attributes, &["code.file.path", "code.filepath"]) {
        let function =
            text_of(attributes, &["code.function.name", "code.function"]).unwrap_or_default();
        let line = line.and_then(|line| u32::try_from(line).ok()).unwrap_or(0);
        return links.find(&file, line, &function);
    }
    span.events.iter().find_map(|event| {
        let text = text_of(&event.attributes, &["exception.stacktrace"])?;
        let frame = stack::frames(&text).into_iter().find(|frame| frame.own)?;
        links.find(&frame.file, frame.line, &frame.function)
    })
}

fn service_times(spans: &[Span], services: &[u32], tree: &Tree, names: &Names) -> Vec<ServiceTime> {
    let mut times: std::collections::BTreeMap<u32, (usize, usize, u64, u64)> =
        std::collections::BTreeMap::new();
    for ((span, service), node) in spans.iter().zip(services).zip(&tree.nodes) {
        let time = times.entry(*service).or_default();
        time.0 += 1;
        time.1 += usize::from(span.failed());
        time.2 += node.alone;
        time.3 += node.critical;
    }
    let mut times: Vec<_> = times.into_iter().collect();
    times.sort_by_key(|(_, time)| std::cmp::Reverse((time.3, time.2)));
    times
        .into_iter()
        .map(|(service, (spans, failed, alone, critical))| ServiceTime {
            name: names.name(service).to_string(),
            spans,
            failed,
            self_ms: millis(alone),
            critical_ms: millis(critical),
        })
        .collect()
}

fn skew(spans: &[Span], services: &[u32], tree: &Tree) -> u64 {
    spans
        .iter()
        .enumerate()
        .filter_map(|(place, span)| {
            let parent = tree.nodes[place].parent?;
            (services[parent] != services[place])
                .then(|| spans[parent].start.saturating_sub(span.start))
        })
        .max()
        .unwrap_or(0)
}

fn draw(
    title: &str,
    total: u64,
    shown: &[usize],
    spans: &[Span],
    services: &[u32],
    tree: &Tree,
    names: &Names,
) -> String {
    let start = spans.first().map_or(0, |span| span.start);
    let drawn: HashSet<usize> = shown.iter().take(DRAWN).copied().collect();
    let mut critical: std::collections::HashMap<usize, Vec<(u64, u64)>> =
        std::collections::HashMap::new();
    for (place, from, to) in tree.path.iter().filter(|part| drawn.contains(&part.0)) {
        let parts = critical.entry(*place).or_default();
        if parts.len() < 200 {
            parts.push((from.saturating_sub(start), to.saturating_sub(start)));
        }
    }
    let bars: Vec<picture::Bar<'_>> = shown
        .iter()
        .take(DRAWN)
        .map(|place| {
            let span = &spans[*place];
            picture::Bar {
                depth: tree.nodes[*place].depth,
                service: services[*place] as usize,
                label: &span.name,
                service_name: names.name(services[*place]),
                start: span.start - start,
                end: span.end.max(span.start) - start,
                failed: span.failed(),
                critical: critical.remove(place).unwrap_or_default(),
            }
        })
        .collect();
    picture::draw(title, total, &bars)
}
