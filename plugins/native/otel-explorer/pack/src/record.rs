//! Makes log records out of lines that are not OTLP: JSON, `key=value` pairs and plain text.

use std::sync::Arc;

use serde_json::Value;

use crate::clock::Clock;
use crate::level;
use crate::model::{Any, Attributes, Log, Origin, Scope, SpanId, TraceId};

/// A record, the service that wrote it and the logger in it.
#[derive(Debug, Default)]
pub struct Record {
    pub log: Log,
    pub service: String,
    pub logger: String,
}

impl Record {
    pub fn origin(&self) -> Origin {
        let mut resource = Attributes::new();
        if !self.service.is_empty() {
            resource.push(("service.name".into(), Any::Text(self.service.clone())));
        }
        Origin {
            resource: Arc::new(resource),
            scope: Arc::new(Scope {
                name: self.logger.clone(),
                ..Scope::default()
            }),
        }
    }
}

const TIMES: [&str; 11] = [
    "time",
    "ts",
    "timestamp",
    "@timestamp",
    "Timestamp",
    "datetime",
    "asctime",
    "eventTime",
    "@t",
    "t",
    "date",
];
const LEVELS: [&str; 9] = [
    "level",
    "severity",
    "lvl",
    "levelname",
    "log.level",
    "loglevel",
    "Level",
    "@l",
    "severityText",
];
const BODIES: [&str; 10] = [
    "msg", "message", "Message", "body", "Body", "@m", "@mt", "text", "log", "event",
];
const TRACES: [&str; 9] = [
    "trace_id",
    "traceId",
    "traceID",
    "TraceId",
    "trace.id",
    "traceid",
    "otelTraceID",
    "logging.googleapis.com/trace",
    "trace",
];
const SPANS: [&str; 8] = [
    "span_id",
    "spanId",
    "spanID",
    "SpanId",
    "span.id",
    "spanid",
    "otelSpanID",
    "logging.googleapis.com/spanId",
];
const SERVICES: [&str; 7] = [
    "service.name",
    "service",
    "serviceName",
    "service_name",
    "otelServiceName",
    "app",
    "application",
];
const LOGGERS: [&str; 6] = [
    "logger",
    "logger_name",
    "loggerName",
    "log.logger",
    "name",
    "category",
];
const ERRORS: [&str; 6] = ["exception", "error", "err", "exc_info", "exc", "Exception"];
const STACKS: [&str; 6] = [
    "stack",
    "stack_trace",
    "stackTrace",
    "stacktrace",
    "error.stack_trace",
    "traceback",
];

/// Takes the first of these fields that `read` understands.
fn take<T>(
    fields: &mut Attributes,
    names: &[&str],
    read: impl Fn(&str, &Any) -> Option<T>,
) -> Option<T> {
    for name in names {
        let Some(place) = fields.iter().position(|(key, _)| key == name) else {
            continue;
        };
        if let Some(value) = read(name, &fields[place].1) {
            fields.remove(place);
            return Some(value);
        }
    }
    None
}

fn moment(clock: Clock, value: &Any) -> Option<u64> {
    match value {
        Any::Text(text) => clock.whole(text),
        Any::Whole(number) => clock.whole(&number.to_string()),
        Any::Real(number) => {
            let nanos = match *number {
                seconds if (1e9..4.2e9).contains(&seconds) => seconds * 1e9,
                millis if (1e12..4.2e12).contains(&millis) => millis * 1e6,
                _ => return None,
            };
            // WHY: a float has no more than microseconds of today.
            Some((nanos / 1e3).round() as u64 * 1_000)
        }
        _ => None,
    }
}

fn plain(value: &Any) -> Option<String> {
    match value {
        Any::Text(text) if !text.is_empty() => Some(text.clone()),
        _ => None,
    }
}

/// The trace out of an identifier, or out of `projects/…/traces/…`.
fn trace(value: &Any) -> Option<TraceId> {
    let text = plain(value)?;
    TraceId::parse(text.rsplit('/').next()?)
}

/// A record out of named fields.
pub fn from_fields(mut fields: Attributes, clock: Clock) -> Record {
    let time = take(&mut fields, &TIMES, |_, value| moment(clock, value)).unwrap_or(0);
    let severity = take(&mut fields, &LEVELS, |_, value| {
        let level = match value {
            Any::Text(name) => level::from_name(name)?,
            Any::Whole(number) => level::from_number(*number)?,
            _ => return None,
        };
        Some((level, value.to_string()))
    })
    .or_else(|| {
        take(&mut fields, &["priority", "PRIORITY"], |_, value| {
            Some((level::from_syslog(value.whole()?)?, String::new()))
        })
    });
    let trace = take(&mut fields, &TRACES, |_, value| trace(value)).unwrap_or_default();
    let span = take(&mut fields, &SPANS, |_, value| {
        SpanId::parse(&plain(value)?)
    })
    .unwrap_or_default();
    let service = take(&mut fields, &SERVICES, |_, value| match value {
        Any::Map(inner) => inner
            .iter()
            .find(|(key, _)| key == "name")
            .and_then(|(_, name)| plain(name)),
        value => plain(value),
    })
    .unwrap_or_default();
    let logger = take(&mut fields, &LOGGERS, |_, value| plain(value)).unwrap_or_default();
    let stack = take(&mut fields, &STACKS, |_, value| plain(value));
    let failure = take(&mut fields, &ERRORS, |_, value| failure(value));
    let body = take(&mut fields, &BODIES, |_, value| match value {
        Any::Empty => None,
        value => Some(value.clone()),
    });
    let (severity, severity_text) = severity.unwrap_or_default();
    let mut log = Log {
        time,
        severity,
        severity_text,
        body: body.unwrap_or_default(),
        attributes: fields,
        trace,
        span,
        ..Log::default()
    };
    let mut parts = failure.unwrap_or_default();
    if parts[2].is_none() {
        parts[2] = stack;
    }
    for (name, value) in ["type", "message", "stacktrace"].into_iter().zip(parts) {
        let name = format!("exception.{name}");
        if let Some(value) = value {
            if !log.attributes.iter().any(|(key, _)| *key == name) {
                log.attributes.push((name, Any::Text(value)));
            }
        }
    }
    Record {
        log,
        service,
        logger,
    }
}

/// Type, message and stack of an error that a logger wrote as a field.
fn failure(value: &Any) -> Option<[Option<String>; 3]> {
    let fields = match value {
        Any::Text(text) if text.contains('\n') => return Some([None, None, Some(text.clone())]),
        Any::Text(text) if !text.is_empty() => return Some([None, Some(text.clone()), None]),
        Any::Map(fields) => fields,
        _ => return None,
    };
    let get = |names: &[&str]| crate::model::find(fields, names).and_then(plain);
    let parts = [
        get(&["type", "name", "class", "kind", "exception_class"]),
        get(&["message", "msg", "exception_message"]),
        get(&[
            "stack",
            "stack_trace",
            "stacktrace",
            "stackTrace",
            "traceback",
        ]),
    ];
    parts.iter().any(Option::is_some).then_some(parts)
}

/// A record out of a JSON object.
pub fn from_json(value: Value, clock: Clock) -> Record {
    match Any::from(value) {
        Any::Map(fields) => from_fields(fields, clock),
        other => Record {
            log: Log {
                body: other,
                ..Log::default()
            },
            ..Record::default()
        },
    }
}

/// The pairs of a line such as `level=info msg="it works" took=3ms`.
pub fn pairs(text: &str) -> Option<Attributes> {
    if text.contains('\n') {
        return None;
    }
    let mut fields = Attributes::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let good = |letter: char| letter.is_alphanumeric() || "_.-@/".contains(letter);
        if key.is_empty() || !key.chars().all(good) {
            return None;
        }
        let value;
        if let Some(inner) = after.strip_prefix('"') {
            let mut escaped = false;
            let end = inner.find(|letter| {
                let ends = letter == '"' && !escaped;
                escaped = letter == '\\' && !escaped;
                ends
            })? + 2;
            let quoted = &after[..end];
            value = serde_json::from_str(quoted)
                .unwrap_or_else(|_| quoted.trim_matches('"').to_string());
            rest = &after[end..];
            if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
                return None;
            }
        } else {
            let end = after.find([' ', '\t']).unwrap_or(after.len());
            value = after[..end].to_string();
            rest = &after[end..];
        }
        let typed = match (value.parse::<i64>(), value.as_str()) {
            (Ok(number), text) if number.to_string() == text => Any::Whole(number),
            (_, "true") => Any::Flag(true),
            (_, "false") => Any::Flag(false),
            _ => Any::Text(value),
        };
        fields.push((key.to_string(), typed));
        rest = rest.trim_start();
    }
    (fields.len() >= 2).then_some(fields)
}

/// Colors and other commands for a terminal are not part of a message.
pub fn without_colors(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('\u{1b}') {
        clean.push_str(&rest[..at]);
        let command = &rest[at + 1..];
        rest = match command.strip_prefix('[') {
            Some(command) => {
                let end = command
                    .find(|letter: char| ('@'..='~').contains(&letter))
                    .map_or(command.len(), |end| end + 1);
                &command[end..]
            }
            None => command,
        };
    }
    clean + rest
}

/// A record out of one or more lines of text.
pub fn from_text(text: &str, clock: Clock) -> Record {
    let text = without_colors(text);
    let mut rest = text.trim_end();
    let mut record = Record::default();
    if let Some((severity, after)) = priority(rest) {
        record.log.severity = severity;
        rest = after;
    }
    if let Some(web) = web_request(rest, clock) {
        record.log = web;
        return record;
    }
    let mut stamped = false;
    if let Some((time, end)) = clock.read(rest) {
        // WHY: Kubernetes writes the level as the first letter of its time.
        record.log.severity = match rest.as_bytes().first() {
            Some(b'I') => 9,
            Some(b'W') => 13,
            Some(b'E') => 17,
            Some(b'F') => 21,
            _ => record.log.severity,
        };
        record.log.time = time;
        rest = rest[end..].trim_start_matches([' ', '\t', ':', ',']);
        stamped = true;
    }
    if stamped && rest.starts_with('{') {
        if let Ok(value @ Value::Object(_)) = serde_json::from_str(rest) {
            let time = record.log.time;
            record = from_json(value, clock);
            if record.log.time == 0 {
                record.log.time = time;
            }
            return record;
        }
    }
    if let Some(fields) = pairs(rest) {
        let time = record.log.time;
        record = from_fields(fields, clock);
        if record.log.time == 0 {
            record.log.time = time;
        }
        return record;
    }
    if stamped {
        if let Some((program, process, message)) = syslog(rest) {
            record.service = program.to_string();
            if let Some(process) = process {
                record
                    .log
                    .attributes
                    .push(("process.pid".into(), Any::Whole(process)));
            }
            rest = message;
        }
    }
    let first = rest.lines().next().unwrap_or_default();
    if let Some((severity, end)) = level::in_front(first) {
        record.log.severity = severity;
        if let Some(end) = end {
            rest = rest[end..].trim_start_matches([' ', '\t', '-', '|']);
        }
    } else if record.log.severity == 0 {
        record.log.severity = failing(rest);
    }
    record.log.body = Any::Text(rest.to_string());
    record
}

/// The severity of a text that has no level but looks like the end of a program.
fn failing(text: &str) -> u8 {
    let first = text.trim_start();
    if first.starts_with("panic: ") || first.starts_with("fatal error: ") {
        return 21;
    }
    let trace = first.starts_with("Traceback (most recent call last)")
        || first.starts_with("Exception in thread")
        || (first.starts_with("thread '") && first.contains("panicked at"))
        || (text.contains('\n') && !crate::stack::frames(text).is_empty());
    if trace {
        17
    } else {
        0
    }
}

/// True for a line that starts as syslog messages do.
pub fn is_syslog(line: &str) -> bool {
    priority(line).is_some()
}

/// `<34>` or `<34>1 ` in front of a syslog message.
fn priority(text: &str) -> Option<(u8, &str)> {
    let (number, rest) = text.strip_prefix('<')?.split_once('>')?;
    let number: i64 = number
        .parse()
        .ok()
        .filter(|number| (0..192).contains(number))?;
    Some((
        level::from_syslog(number % 8)?,
        rest.strip_prefix("1 ").unwrap_or(rest),
    ))
}

/// `host program[123]: message`.
fn syslog(text: &str) -> Option<(&str, Option<i64>, &str)> {
    let (host, rest) = text.split_once(' ')?;
    let (tag, message) = rest.split_once(": ")?;
    let word = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|letter| letter.is_alphanumeric() || "._-/@".contains(letter))
    };
    let (program, process) = match tag.split_once('[') {
        Some((program, process)) => (program, Some(process.strip_suffix(']')?.parse().ok()?)),
        None => return None,
    };
    (word(host) && word(program)).then_some((program, process, message))
}

/// A line of the access log of a web server.
fn web_request(text: &str, clock: Clock) -> Option<Log> {
    let (client, rest) = text.split_once(' ')?;
    let open = rest.find(" [").filter(|open| *open < 200)?;
    let (time, end) = clock.read(&rest[open + 1..])?;
    let request = rest[open + 1 + end..].trim_start().strip_prefix('"')?;
    let (request, rest) = request.split_once('"')?;
    let mut numbers = rest.split_whitespace();
    let status: i64 = numbers.next()?.parse().ok()?;
    let size: Option<i64> = numbers.next().and_then(|size| size.parse().ok());
    let mut words = request.split(' ');
    let (method, target) = (words.next()?, words.next().unwrap_or_default());
    let mut attributes = vec![
        ("client.address".into(), Any::Text(client.to_string())),
        ("http.request.method".into(), Any::Text(method.to_string())),
        ("url.path".into(), Any::Text(target.to_string())),
        ("http.response.status_code".into(), Any::Whole(status)),
    ];
    if let Some(size) = size {
        attributes.push(("http.response.body.size".into(), Any::Whole(size)));
    }
    Some(Log {
        time,
        severity: match status {
            500.. => 17,
            400.. => 13,
            _ => 9,
        },
        body: Any::Text(format!("{method} {target} {status}")),
        attributes,
        ..Log::default()
    })
}
