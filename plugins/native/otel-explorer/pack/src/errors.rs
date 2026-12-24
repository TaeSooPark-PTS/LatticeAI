//! Puts errors together that have the same cause.

use std::collections::{HashMap, HashSet};

use lattice_pack_sdk::{Host, Outcome, PackResult, Request};
use serde::{Deserialize, Serialize};

use crate::bars::{Add, Bars, Shown};
use crate::clock::utc;
use crate::filter::FilterInput;
use crate::input::{Place, Reader, Source};
use crate::mask::Masked;
use crate::model::{text_of, Attributes, Item, Log, Origin, Span, SpanId, TraceId};
use crate::shape;
use crate::source::{Link, Links};
use crate::stack::{self, Frame};
use crate::text::{first_line, short};

/// So many different errors are told apart. The rest is counted together.
const MOST: usize = 20_000;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    filter: FilterInput,
    text: String,
    order: Order,
    skip: usize,
    limit: usize,
    bars: usize,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            filter: FilterInput::default(),
            text: String::new(),
            order: Order::Frequent,
            skip: 0,
            limit: 50,
            bars: 60,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Order {
    Frequent,
    Newest,
    /// Those that were first seen last.
    New,
}

#[derive(Serialize)]
struct Output<'a> {
    sources: &'a [Source],
    masked: Vec<Masked>,
    errors: u64,
    groups: usize,
    items: Vec<GroupItem>,
    /// Errors that belong to no group, since there are too many different ones.
    not_grouped: u64,
    over_time: Shown<Count>,
    source_links: bool,
}

#[derive(Serialize)]
struct GroupItem {
    id: String,
    kind: String,
    message: String,
    count: u64,
    traces: usize,
    services: Vec<String>,
    /// Operations or loggers that it happened in.
    operations: Vec<String>,
    first: Option<String>,
    last: Option<String>,
    /// The place in the program, the own code first.
    frames: Vec<FrameItem>,
    examples: Vec<Example>,
    #[serde(skip_serializing_if = "String::is_empty")]
    stack: String,
}

#[derive(Serialize)]
struct FrameItem {
    file: String,
    line: u32,
    function: String,
    own: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<Link>,
}

#[derive(Clone, Serialize)]
struct Example {
    #[serde(skip_serializing_if = "String::is_empty")]
    trace: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    span: String,
    time: Option<String>,
    message: String,
    file: String,
    #[serde(skip_serializing_if = "is_zero")]
    line: u64,
}

fn is_zero(line: &u64) -> bool {
    *line == 0
}

#[derive(Default, Serialize)]
struct Count {
    errors: u64,
}

impl Add for Count {
    fn add(&mut self, other: Self) {
        self.errors += other.errors;
    }
}

/// An error out of a span or a log record.
struct Failure<'a> {
    kind: String,
    message: String,
    stack: String,
    time: u64,
    trace: TraceId,
    span: SpanId,
    operation: &'a str,
    place: Place,
    from_log: bool,
}

#[derive(Default)]
struct Group {
    kind: String,
    message: String,
    count: u64,
    traces: HashSet<TraceId>,
    services: Vec<String>,
    operations: Vec<String>,
    first: u64,
    last: u64,
    stack: String,
    frames: Vec<Frame>,
    examples: Vec<(Example, Place)>,
}

/// The names of the errors, and what was counted.
struct Groups {
    groups: HashMap<u64, Group>,
    /// How often spans and log records tell of an error, as both may mean the same one.
    known: HashMap<(TraceId, SpanId, u64), [u32; 2]>,
    errors: u64,
    not_grouped: u64,
    bars: Bars<Count>,
    text: String,
}

/// A number that is the same on every computer.
fn number(parts: &[&str]) -> u64 {
    let mut number = 0xCBF2_9CE4_8422_2325_u64;
    for byte in parts.iter().flat_map(|part| part.bytes().chain([0])) {
        number = (number ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3);
    }
    number
}

impl Groups {
    fn take(&mut self, origin: &Origin, failure: &Failure<'_>) {
        if !self.text.is_empty()
            && !failure.message.to_lowercase().contains(&self.text)
            && !failure.kind.to_lowercase().contains(&self.text)
        {
            return;
        }
        let frames = stack::frames(&failure.stack);
        let spot = frames
            .iter()
            .find(|frame| frame.own)
            .or_else(|| frames.first());
        let id = match spot {
            // WHY: lines move with every release, functions seldom do.
            Some(frame) if frame.function.is_empty() => {
                number(&[&failure.kind, &frame.file, &frame.line.to_string()])
            }
            Some(frame) => number(&[&failure.kind, &frame.file, &frame.function]),
            None => number(&[
                &failure.kind,
                &shape::of(first_line(&failure.message)),
                origin.service(),
            ]),
        };
        let once = (failure.trace, failure.span, id);
        if !failure.span.is_none() && self.known.len() < 2_000_000 {
            let told = self.known.entry(once).or_default();
            let own = usize::from(failure.from_log);
            told[own] = told[own].saturating_add(1);
            if told[own] <= told[1 - own] {
                return;
            }
        }
        self.errors += 1;
        self.bars.add(failure.time, Count { errors: 1 });
        if self.groups.len() >= MOST && !self.groups.contains_key(&id) {
            self.not_grouped += 1;
            return;
        }
        let group = self.groups.entry(id).or_default();
        if group.count == 0 {
            group.kind = short(&failure.kind, 200);
            group.message = short(first_line(&failure.message), 500);
            group.first = failure.time;
            group.stack = short(&failure.stack, 8_000);
            group.frames = frames;
        }
        group.count += 1;
        if failure.time > 0 {
            group.first = match group.first {
                0 => failure.time,
                first => first.min(failure.time),
            };
            group.last = group.last.max(failure.time);
        }
        if !failure.trace.is_none() && group.traces.len() < 100_000 {
            group.traces.insert(failure.trace);
        }
        remember(&mut group.services, origin.service());
        remember(&mut group.operations, failure.operation);
        let none = |id: String, none: bool| if none { String::new() } else { id };
        let example = Example {
            trace: none(failure.trace.to_string(), failure.trace.is_none()),
            span: none(failure.span.to_string(), failure.span.is_none()),
            time: utc(failure.time),
            message: short(first_line(&failure.message), 500),
            file: String::new(),
            line: failure.place.line,
        };
        // WHY: the first and the last ones tell more than five in a row.
        if group.examples.len() == 5 {
            group.examples.remove(2);
        }
        group.examples.push((example, failure.place));
    }
}

fn remember(names: &mut Vec<String>, name: &str) {
    if !name.is_empty() && names.len() < 20 && !names.iter().any(|known| known == name) {
        names.push(short(name, 200));
    }
}

/// Kind, message and stack out of `exception.*`.
fn exception(attributes: &Attributes) -> Option<[String; 3]> {
    let kind = text_of(attributes, &["exception.type"]);
    let message = text_of(attributes, &["exception.message"]);
    let stack = text_of(attributes, &["exception.stacktrace"]).unwrap_or_default();
    if kind.is_none() && message.is_none() && stack.is_empty() {
        return None;
    }
    let (other_kind, other_message) = stack::error(&stack).unwrap_or_default();
    Some([
        kind.unwrap_or(other_kind),
        message.unwrap_or(other_message),
        stack,
    ])
}

fn from_span(span: &Span, place: Place, each: &mut dyn FnMut(Failure<'_>)) {
    let mut found = false;
    for event in &span.events {
        let Some([kind, message, stack]) = exception(&event.attributes) else {
            continue;
        };
        found = true;
        each(Failure {
            kind,
            message,
            stack,
            time: if event.time == 0 {
                span.end
            } else {
                event.time
            },
            trace: span.trace,
            span: span.id,
            operation: &span.name,
            place,
            from_log: false,
        });
    }
    if found || !span.failed() {
        return;
    }
    let attributes = &span.attributes;
    let code = text_of(
        attributes,
        &[
            "error.type",
            "http.response.status_code",
            "http.status_code",
            "rpc.grpc.status_code",
            "db.response.status_code",
        ],
    );
    let message = match (&span.status_message, &code) {
        (message, _) if !message.is_empty() => message.clone(),
        (_, Some(code)) => format!("{} failed with {code}", span.name),
        _ => format!("{} failed", span.name),
    };
    each(Failure {
        kind: code.unwrap_or_else(|| "error".into()),
        message,
        stack: text_of(attributes, &["exception.stacktrace"]).unwrap_or_default(),
        time: span.end,
        trace: span.trace,
        span: span.id,
        operation: &span.name,
        place,
        from_log: false,
    });
}

fn from_log(log: &Log, origin: &Origin, place: Place, each: &mut dyn FnMut(Failure<'_>)) {
    let known = exception(&log.attributes);
    if log.severity < 17 && known.is_none() {
        return;
    }
    let body = log.body.to_string();
    let [kind, mut message, mut stack] = known.unwrap_or_default();
    let mut kind = kind;
    if stack.is_empty() && body.contains('\n') && !stack::frames(&body).is_empty() {
        stack.clone_from(&body);
    }
    if kind.is_empty() || message.is_empty() {
        let source = if stack.is_empty() { &body } else { &stack };
        if let Some((found, text)) = stack::error(source) {
            if kind.is_empty() {
                kind = found;
            }
            if message.is_empty() {
                message = text;
            }
        }
    }
    if message.is_empty() {
        message = body;
    }
    if kind.is_empty() {
        kind = log.level().to_string();
    }
    each(Failure {
        kind,
        message,
        stack,
        time: log.when(),
        trace: log.trace,
        span: log.span,
        operation: &origin.scope.name,
        place,
        from_log: true,
    });
}

pub fn errors(host: &dyn Host, request: &Request, input: &Input) -> PackResult<Outcome> {
    let mut reader = Reader::new(host, request)?;
    let filter = input.filter.ready(reader.clock)?;
    let mut groups = Groups {
        groups: HashMap::new(),
        known: HashMap::new(),
        errors: 0,
        not_grouped: 0,
        bars: Bars::new(input.bars, request.utc_offset_minutes),
        text: input.text.to_lowercase(),
    };
    reader.read(&mut |place, origin, item| {
        match item {
            Item::Span(span)
                if filter.in_time(span.start) && filter.fits(origin, &span.attributes) =>
            {
                from_span(&span, place, &mut |failure| groups.take(origin, &failure));
            }
            Item::Log(log)
                if filter.in_time(log.when()) && filter.fits(origin, &log.attributes) =>
            {
                from_log(&log, origin, place, &mut |failure| {
                    groups.take(origin, &failure)
                });
            }
            _ => {}
        }
        Ok(())
    })?;
    let count = groups.groups.len();
    let mut sorted: Vec<(u64, Group)> = groups.groups.into_iter().collect();
    sorted.sort_by_key(|(id, group)| {
        let rank = match input.order {
            Order::Frequent => (group.count, group.last),
            Order::Newest => (group.last, group.count),
            Order::New => (group.first, group.count),
        };
        (std::cmp::Reverse(rank), *id)
    });
    let mut links = Links::new(host);
    let items = sorted
        .into_iter()
        .skip(input.skip)
        .take(input.limit)
        .map(|(id, group)| item(id, group, &reader.sources, &mut links))
        .collect();
    Outcome::of(&Output {
        masked: reader.masked(),
        sources: &reader.sources,
        errors: groups.errors,
        groups: count,
        items,
        not_grouped: groups.not_grouped,
        over_time: groups.bars.show(),
        source_links: links.available(),
    })
}

fn item(id: u64, group: Group, sources: &[Source], links: &mut Links<'_>) -> GroupItem {
    let mut frames = group.frames;
    frames.sort_by_key(|frame| !frame.own);
    GroupItem {
        id: format!("{id:016x}"),
        kind: group.kind,
        message: group.message,
        count: group.count,
        traces: group.traces.len(),
        services: group.services,
        operations: group.operations,
        first: utc(group.first),
        last: utc(group.last),
        frames: frames
            .into_iter()
            .take(10)
            .enumerate()
            .map(|(place, frame)| FrameItem {
                source: (frame.own && place < 3)
                    .then(|| links.find(&frame.file, frame.line, &frame.function))
                    .flatten(),
                file: frame.file,
                line: frame.line,
                function: frame.function,
                own: frame.own,
            })
            .collect(),
        examples: group
            .examples
            .into_iter()
            .map(|(mut example, place)| {
                example.file = sources
                    .get(place.file as usize)
                    .map(|source| source.file.clone())
                    .unwrap_or_default();
                example
            })
            .collect(),
        stack: group.stack,
    }
}
