//! Spans, log records and metrics as OpenTelemetry defines them, whatever file they came from.

use std::fmt;
use std::sync::Arc;

use serde_json::{Map, Number, Value};

/// A value of an attribute or a log body.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Any {
    #[default]
    Empty,
    Text(String),
    Flag(bool),
    Whole(i64),
    Real(f64),
    List(Vec<Any>),
    Map(Attributes),
}

/// Attributes in the order they came in.
pub type Attributes = Vec<(String, Any)>;

/// The value of the first of these attributes that is there.
pub fn find<'a>(attributes: &'a Attributes, names: &[&str]) -> Option<&'a Any> {
    names.iter().find_map(|name| {
        attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    })
}

/// The first of these attributes as text.
pub fn text_of(attributes: &Attributes, names: &[&str]) -> Option<String> {
    find(attributes, names)
        .map(Any::to_string)
        .filter(|text| !text.is_empty())
}

impl Any {
    pub fn whole(&self) -> Option<i64> {
        match self {
            Self::Whole(value) => Some(*value),
            Self::Text(text) => text.parse().ok(),
            _ => None,
        }
    }

    pub fn json(&self) -> Value {
        match self {
            Self::Empty => Value::Null,
            Self::Text(text) => Value::String(text.clone()),
            Self::Flag(flag) => Value::Bool(*flag),
            Self::Whole(value) => Value::from(*value),
            Self::Real(value) => real(*value),
            Self::List(items) => Value::Array(items.iter().map(Self::json).collect()),
            Self::Map(fields) => Value::Object(object(fields)),
        }
    }
}

impl From<Value> for Any {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Empty,
            Value::Bool(flag) => Self::Flag(flag),
            Value::Number(number) => match (number.as_i64(), number.as_f64()) {
                (Some(whole), _) => Self::Whole(whole),
                (None, Some(real)) => Self::Real(real),
                (None, None) => Self::Text(number.to_string()),
            },
            Value::String(text) => Self::Text(text),
            Value::Array(items) => Self::List(items.into_iter().map(Self::from).collect()),
            Value::Object(fields) => Self::Map(
                fields
                    .into_iter()
                    .map(|(name, value)| (name, Self::from(value)))
                    .collect(),
            ),
        }
    }
}

impl fmt::Display for Any {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => Ok(()),
            Self::Text(text) => out.write_str(text),
            Self::Flag(flag) => flag.fmt(out),
            Self::Whole(value) => value.fmt(out),
            Self::Real(value) => value.fmt(out),
            Self::List(_) | Self::Map(_) => self.json().fmt(out),
        }
    }
}

/// A number as JSON, with at most twelve digits. JSON has no infinity.
pub fn real(value: f64) -> Value {
    let short = format!("{value:.11e}").parse().unwrap_or(value);
    Number::from_f64(short).map_or(Value::Null, Value::Number)
}

pub fn object(attributes: &Attributes) -> Map<String, Value> {
    attributes
        .iter()
        .map(|(name, value)| (name.clone(), value.json()))
        .collect()
}

/// Sixteen bytes that name a trace; all zero when there is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TraceId(pub u128);

/// Eight bytes that name a span; all zero when there is none.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SpanId(pub u64);

impl TraceId {
    /// Reads 32 hexadecimal digits. Zipkin and Datadog also write shorter ones.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let digits = (16..=32).contains(&text.len()) && is_hex(text);
        let id = digits.then(|| u128::from_str_radix(text, 16).ok())??;
        (id != 0).then_some(Self(id))
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

impl SpanId {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let id =
            (text.len() == 16 && is_hex(text)).then(|| u64::from_str_radix(text, 16).ok())??;
        (id != 0).then_some(Self(id))
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }
}

fn is_hex(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl fmt::Display for TraceId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{:032x}", self.0)
    }
}

impl fmt::Display for SpanId {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{:016x}", self.0)
    }
}

/// The program that sent something, and the library in it that made it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Origin {
    pub resource: Arc<Attributes>,
    pub scope: Arc<Scope>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    pub name: String,
    pub version: String,
    pub attributes: Attributes,
}

impl Origin {
    /// The name of the service; empty when it is not known.
    pub fn service(&self) -> &str {
        match find(&self.resource, &["service.name"]) {
            Some(Any::Text(name)) => name,
            _ => "",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Span {
    pub trace: TraceId,
    pub id: SpanId,
    pub parent: SpanId,
    pub name: String,
    /// 1 internal, 2 server, 3 client, 4 producer, 5 consumer.
    pub kind: u8,
    pub start: u64,
    pub end: u64,
    pub attributes: Attributes,
    pub events: Vec<Event>,
    pub links: Vec<Link>,
    /// 1 fine, 2 failed.
    pub status: u8,
    pub status_message: String,
    pub state: String,
}

impl Span {
    pub fn failed(&self) -> bool {
        self.status == 2
    }

    pub fn duration(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }

    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            2 => "server",
            3 => "client",
            4 => "producer",
            5 => "consumer",
            _ => "internal",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Event {
    pub time: u64,
    pub name: String,
    pub attributes: Attributes,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Link {
    pub trace: TraceId,
    pub span: SpanId,
    pub attributes: Attributes,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Log {
    /// Nanoseconds since 1970; 0 when the record has no time.
    pub time: u64,
    pub observed: u64,
    /// 1 to 24 as OpenTelemetry counts them; 0 when it is not known.
    pub severity: u8,
    pub severity_text: String,
    pub body: Any,
    pub attributes: Attributes,
    pub trace: TraceId,
    pub span: SpanId,
    pub event: String,
}

impl Log {
    /// When it happened, or when it was noticed.
    pub fn when(&self) -> u64 {
        if self.time == 0 {
            self.observed
        } else {
            self.time
        }
    }

    pub fn level(&self) -> &'static str {
        level(self.severity)
    }
}

pub fn level(severity: u8) -> &'static str {
    match severity {
        1..=4 => "trace",
        5..=8 => "debug",
        9..=12 => "info",
        13..=16 => "warn",
        17..=20 => "error",
        21..=24 => "fatal",
        _ => "unknown",
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metric {
    pub name: String,
    pub description: String,
    pub unit: String,
    pub data: Data,
}

/// How the points of a metric follow each other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Counting {
    /// Every point holds what came since the last one.
    Delta,
    /// Every point holds everything since the start.
    #[default]
    Cumulative,
}

impl Counting {
    pub fn from_number(number: u64) -> Self {
        if number == 1 {
            Self::Delta
        } else {
            Self::Cumulative
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Data {
    Gauge(Vec<Point<f64>>),
    Sum {
        points: Vec<Point<f64>>,
        counting: Counting,
        rising: bool,
    },
    Histogram(Vec<Point<Buckets>>, Counting),
    Exponential(Vec<Point<Exponential>>, Counting),
    Summary(Vec<Point<Summary>>),
}

impl Default for Data {
    fn default() -> Self {
        Self::Gauge(Vec::new())
    }
}

impl Data {
    pub fn points(&self) -> usize {
        match self {
            Self::Gauge(points) | Self::Sum { points, .. } => points.len(),
            Self::Histogram(points, _) => points.len(),
            Self::Exponential(points, _) => points.len(),
            Self::Summary(points) => points.len(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Point<T> {
    pub start: u64,
    pub time: u64,
    pub attributes: Attributes,
    pub value: T,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Buckets {
    pub count: u64,
    pub sum: Option<f64>,
    pub smallest: Option<f64>,
    pub largest: Option<f64>,
    pub bounds: Vec<f64>,
    pub counts: Vec<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Exponential {
    pub count: u64,
    pub sum: Option<f64>,
    pub smallest: Option<f64>,
    pub largest: Option<f64>,
    pub scale: i32,
    pub zeros: u64,
    pub above: Range,
    pub below: Range,
}

/// Counts of neighbouring exponential buckets, the first one at `offset`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Range {
    pub offset: i32,
    pub counts: Vec<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    pub count: u64,
    pub sum: f64,
    pub quantiles: Vec<(f64, f64)>,
}

/// One thing out of a file.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Span(Span),
    Log(Log),
    Metric(Metric),
}

/// Takes what a file holds, one by one.
pub type Each<'a> = dyn FnMut(&Origin, Item) -> lattice_pack_sdk::PackResult<()> + 'a;
