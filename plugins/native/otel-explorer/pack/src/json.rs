//! Reads OTLP as JSON.
//!
//! It is lenient: numbers of 64 bits may be texts or numbers, enumerations may be names or
//! numbers, and fields may be written in either of the two styles of protobuf.

use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use lattice_pack_sdk::PackResult;
use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::Value;

use crate::model::{
    Any, Attributes, Buckets, Counting, Data, Each, Event, Exponential, Item, Link, Log, Metric,
    Origin, Point, Range, Scope, Span, SpanId, Summary, TraceId,
};

/// A whole export. More than one of the three may be there.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Export {
    #[serde(alias = "resource_spans")]
    resource_spans: Vec<SpanGroup>,
    #[serde(alias = "resource_logs")]
    resource_logs: Vec<LogGroup>,
    #[serde(alias = "resource_metrics")]
    resource_metrics: Vec<MetricGroup>,
}

macro_rules! groups {
    ($group:ident, $scoped:ident, $groups:literal, $old:literal, $records:literal, $record:ty, $snake:literal) => {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct $group {
            resource: Resource,
            #[serde(rename = $groups, alias = $old)]
            groups: Vec<$scoped>,
        }

        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct $scoped {
            #[serde(alias = "instrumentationLibrary")]
            scope: ScopeJson,
            #[serde(rename = $records, alias = $snake)]
            records: Vec<$record>,
        }
    };
}

groups!(
    SpanGroup,
    ScopeSpans,
    "scopeSpans",
    "scope_spans",
    "spans",
    SpanJson,
    "span"
);
groups!(
    LogGroup,
    ScopeLogs,
    "scopeLogs",
    "scope_logs",
    "logRecords",
    LogJson,
    "log_records"
);
groups!(
    MetricGroup,
    ScopeMetrics,
    "scopeMetrics",
    "scope_metrics",
    "metrics",
    MetricJson,
    "metric"
);

#[derive(Default, Deserialize)]
#[serde(default)]
struct Resource {
    #[serde(deserialize_with = "pairs")]
    attributes: Attributes,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ScopeJson {
    name: String,
    version: String,
    #[serde(deserialize_with = "pairs")]
    attributes: Attributes,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SpanJson {
    #[serde(alias = "trace_id")]
    trace_id: Id,
    #[serde(alias = "span_id")]
    span_id: Id,
    #[serde(alias = "parent_span_id")]
    parent_span_id: Id,
    #[serde(alias = "trace_state")]
    trace_state: String,
    name: String,
    kind: Choice,
    #[serde(alias = "start_time_unix_nano")]
    start_time_unix_nano: Large,
    #[serde(alias = "end_time_unix_nano")]
    end_time_unix_nano: Large,
    #[serde(deserialize_with = "pairs")]
    attributes: Attributes,
    events: Vec<EventJson>,
    links: Vec<LinkJson>,
    status: StatusJson,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct EventJson {
    #[serde(alias = "time_unix_nano")]
    time_unix_nano: Large,
    name: String,
    #[serde(deserialize_with = "pairs")]
    attributes: Attributes,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LinkJson {
    #[serde(alias = "trace_id")]
    trace_id: Id,
    #[serde(alias = "span_id")]
    span_id: Id,
    #[serde(deserialize_with = "pairs")]
    attributes: Attributes,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct StatusJson {
    code: Choice,
    message: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LogJson {
    #[serde(alias = "time_unix_nano")]
    time_unix_nano: Large,
    #[serde(alias = "observed_time_unix_nano")]
    observed_time_unix_nano: Large,
    #[serde(alias = "severity_number")]
    severity_number: Choice,
    #[serde(alias = "severity_text")]
    severity_text: String,
    #[serde(deserialize_with = "body")]
    body: Any,
    #[serde(deserialize_with = "pairs")]
    attributes: Attributes,
    #[serde(alias = "trace_id")]
    trace_id: Id,
    #[serde(alias = "span_id")]
    span_id: Id,
    #[serde(alias = "event_name")]
    event_name: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct MetricJson {
    name: String,
    description: String,
    unit: String,
    gauge: Option<Points<NumberJson>>,
    sum: Option<Points<NumberJson>>,
    histogram: Option<Points<BucketsJson>>,
    #[serde(alias = "exponential_histogram")]
    exponential_histogram: Option<Points<ExponentialJson>>,
    summary: Option<Points<SummaryJson>>,
}

#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Points<T> {
    #[serde(alias = "data_points")]
    data_points: Vec<T>,
    #[serde(alias = "aggregation_temporality")]
    aggregation_temporality: Choice,
    #[serde(alias = "is_monotonic")]
    is_monotonic: bool,
}

impl<T> Default for Points<T> {
    fn default() -> Self {
        Self {
            data_points: Vec::new(),
            aggregation_temporality: Choice(0),
            is_monotonic: false,
        }
    }
}

impl<T> Points<T> {
    fn counting(&self) -> Counting {
        Counting::from_number(self.aggregation_temporality.0)
    }
}

/// What every kind of point has, and the fields of all of them.
macro_rules! point_json {
    ($name:ident { $($(#[$meta:meta])* $field:ident: $kind:ty,)* }) => {
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct $name {
            #[serde(alias = "start_time_unix_nano")]
            start_time_unix_nano: Large,
            #[serde(alias = "time_unix_nano")]
            time_unix_nano: Large,
            #[serde(deserialize_with = "pairs")]
            attributes: Attributes,
            $($(#[$meta])* $field: $kind,)*
        }

        impl $name {
            fn point<T>(self, value: impl FnOnce(Self) -> T) -> Point<T>
            where
                Self: Sized,
            {
                let mut this = self;
                Point {
                    start: this.start_time_unix_nano.0,
                    time: this.time_unix_nano.0,
                    attributes: std::mem::take(&mut this.attributes),
                    value: value(this),
                }
            }
        }
    };
}

point_json!(NumberJson {
    #[serde(alias = "as_double")]
    as_double: Option<Real>,
    #[serde(alias = "as_int")]
    as_int: Option<Real>,
});

point_json!(BucketsJson {
    count: Large,
    sum: Option<Real>,
    min: Option<Real>,
    max: Option<Real>,
    #[serde(alias = "bucket_counts")]
    bucket_counts: Vec<Large>,
    #[serde(alias = "explicit_bounds")]
    explicit_bounds: Vec<Real>,
});

point_json!(ExponentialJson {
    count: Large,
    sum: Option<Real>,
    min: Option<Real>,
    max: Option<Real>,
    scale: i32,
    #[serde(alias = "zero_count")]
    zero_count: Large,
    positive: RangeJson,
    negative: RangeJson,
});

point_json!(SummaryJson {
    count: Large,
    sum: Option<Real>,
    #[serde(alias = "quantile_values")]
    quantile_values: Vec<QuantileJson>,
});

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RangeJson {
    offset: i32,
    #[serde(alias = "bucket_counts")]
    bucket_counts: Vec<Large>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct QuantileJson {
    quantile: Real,
    value: Real,
}

/// A number of 64 bits, as a text or a number.
#[derive(Clone, Copy, Default)]
struct Large(u64);

/// A number that may be a text such as `NaN`.
#[derive(Clone, Copy, Default)]
struct Real(f64);

/// A member of an enumeration, as its number or its name.
#[derive(Clone, Copy, Default)]
struct Choice(u64);

/// An identifier as hexadecimal digits, or in base64 as protobuf's own rules have it.
#[derive(Default)]
struct Id(String);

struct Scalar<T>(PhantomData<T>);

trait FromScalar: Sized {
    fn from_text(text: &str) -> Option<Self>;
    fn from_whole(value: u64) -> Option<Self>;
    fn from_real(value: f64) -> Option<Self>;
}

impl<T: FromScalar> Visitor<'_> for Scalar<T> {
    type Value = T;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("a number or a text")
    }

    fn visit_str<E: Error>(self, text: &str) -> Result<T, E> {
        T::from_text(text).ok_or_else(|| E::custom("not a value of this field"))
    }

    fn visit_u64<E: Error>(self, value: u64) -> Result<T, E> {
        T::from_whole(value).ok_or_else(|| E::custom("not a value of this field"))
    }

    fn visit_i64<E: Error>(self, value: i64) -> Result<T, E> {
        self.visit_f64(value as f64)
    }

    fn visit_f64<E: Error>(self, value: f64) -> Result<T, E> {
        T::from_real(value).ok_or_else(|| E::custom("not a value of this field"))
    }

    fn visit_unit<E: Error>(self) -> Result<T, E> {
        self.visit_u64(0)
    }
}

macro_rules! scalar {
    ($($name:ident),*) => {$(
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
                from.deserialize_any(Scalar(PhantomData))
            }
        }
    )*};
}

scalar!(Large, Real, Choice, Id);

impl FromScalar for Large {
    fn from_text(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }

    fn from_whole(value: u64) -> Option<Self> {
        Some(Self(value))
    }

    fn from_real(value: f64) -> Option<Self> {
        (value >= 0.0).then_some(Self(value as u64))
    }
}

impl FromScalar for Real {
    fn from_text(text: &str) -> Option<Self> {
        text.parse().ok().map(Self)
    }

    fn from_whole(value: u64) -> Option<Self> {
        Some(Self(value as f64))
    }

    fn from_real(value: f64) -> Option<Self> {
        Some(Self(value))
    }
}

/// The names of the enumerations of OTLP that matter here, without what they start with.
const CHOICES: [(&str, u64); 17] = [
    ("SPAN_KIND_INTERNAL", 1),
    ("SPAN_KIND_SERVER", 2),
    ("SPAN_KIND_CLIENT", 3),
    ("SPAN_KIND_PRODUCER", 4),
    ("SPAN_KIND_CONSUMER", 5),
    ("STATUS_CODE_OK", 1),
    ("STATUS_CODE_ERROR", 2),
    ("AGGREGATION_TEMPORALITY_DELTA", 1),
    ("AGGREGATION_TEMPORALITY_CUMULATIVE", 2),
    ("SEVERITY_NUMBER_TRACE", 1),
    ("SEVERITY_NUMBER_DEBUG", 5),
    ("SEVERITY_NUMBER_INFO", 9),
    ("SEVERITY_NUMBER_WARN", 13),
    ("SEVERITY_NUMBER_ERROR", 17),
    ("SEVERITY_NUMBER_FATAL", 21),
    ("Ok", 1),
    ("Error", 2),
];

impl FromScalar for Choice {
    fn from_text(text: &str) -> Option<Self> {
        if let Ok(number) = text.parse() {
            return Some(Self(number));
        }
        let named = |text: &str| {
            CHOICES
                .iter()
                .find(|(name, _)| *name == text)
                .map(|(_, number)| *number)
        };
        // WHY: severities have four steps each, such as SEVERITY_NUMBER_WARN3.
        let stepped = || {
            let (name, step) = text.split_at_checked(text.len().checked_sub(1)?)?;
            let step: u64 = step.parse().ok().filter(|step| (2..=4).contains(step))?;
            named(name).map(|number| number + step - 1)
        };
        Some(Self(named(text).or_else(stepped).unwrap_or(0)))
    }

    fn from_whole(value: u64) -> Option<Self> {
        Some(Self(value))
    }

    fn from_real(_: f64) -> Option<Self> {
        Some(Self(0))
    }
}

impl FromScalar for Id {
    fn from_text(text: &str) -> Option<Self> {
        Some(Self(text.to_string()))
    }

    fn from_whole(_: u64) -> Option<Self> {
        Some(Self::default())
    }

    fn from_real(_: f64) -> Option<Self> {
        None
    }
}

impl Id {
    fn bytes(&self) -> Option<Vec<u8>> {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(&self.0)
            .ok()
    }

    fn trace(&self) -> TraceId {
        let folded = || {
            let bytes = self.bytes().filter(|bytes| bytes.len() == 16)?;
            Some(TraceId(
                bytes.iter().fold(0, |id, byte| id << 8 | u128::from(*byte)),
            ))
        };
        TraceId::parse(&self.0).or_else(folded).unwrap_or_default()
    }

    fn span(&self) -> SpanId {
        let folded = || {
            let bytes = self.bytes().filter(|bytes| bytes.len() == 8)?;
            Some(SpanId(
                bytes.iter().fold(0, |id, byte| id << 8 | u64::from(*byte)),
            ))
        };
        SpanId::parse(&self.0).or_else(folded).unwrap_or_default()
    }
}

/// Attributes, as a list of keys and values or as a plain object.
fn pairs<'de, D: Deserializer<'de>>(from: D) -> Result<Attributes, D::Error> {
    struct Pairs;
    impl<'de> Visitor<'de> for Pairs {
        type Value = Attributes;

        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            out.write_str("attributes")
        }

        fn visit_unit<E: Error>(self) -> Result<Attributes, E> {
            Ok(Vec::new())
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Attributes, A::Error> {
            let mut list = Vec::new();
            while let Some(pair) = items.next_element::<PairJson>()? {
                list.push((pair.key, pair.value.0));
            }
            Ok(list)
        }

        fn visit_map<A: MapAccess<'de>>(self, mut items: A) -> Result<Attributes, A::Error> {
            let mut list = Vec::new();
            while let Some((key, value)) = items.next_entry::<String, Value>()? {
                list.push((key, Any::from(value)));
            }
            Ok(list)
        }
    }
    from.deserialize_any(Pairs)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PairJson {
    key: String,
    value: AnyJson,
}

/// A value in the form `{"stringValue": …}`.
#[derive(Default)]
struct AnyJson(Any);

impl<'de> Deserialize<'de> for AnyJson {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Items {
            values: Vec<AnyJson>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Fields {
            #[serde(deserialize_with = "pairs")]
            values: Attributes,
        }
        struct Typed;
        impl<'de> Visitor<'de> for Typed {
            type Value = AnyJson;

            fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
                out.write_str("a typed value")
            }

            fn visit_unit<E: Error>(self) -> Result<AnyJson, E> {
                Ok(AnyJson::default())
            }

            fn visit_str<E: Error>(self, text: &str) -> Result<AnyJson, E> {
                Ok(AnyJson(Any::Text(text.to_string())))
            }

            fn visit_bool<E: Error>(self, flag: bool) -> Result<AnyJson, E> {
                Ok(AnyJson(Any::Flag(flag)))
            }

            fn visit_i64<E: Error>(self, value: i64) -> Result<AnyJson, E> {
                Ok(AnyJson(Any::Whole(value)))
            }

            fn visit_u64<E: Error>(self, value: u64) -> Result<AnyJson, E> {
                Ok(AnyJson(Any::Whole(value as i64)))
            }

            fn visit_f64<E: Error>(self, value: f64) -> Result<AnyJson, E> {
                Ok(AnyJson(Any::Real(value)))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut items: A) -> Result<AnyJson, A::Error> {
                let mut value = Any::Empty;
                while let Some(name) = items.next_key::<String>()? {
                    value = match name.as_str() {
                        "stringValue" | "string_value" => Any::Text(items.next_value()?),
                        "boolValue" | "bool_value" => Any::Flag(items.next_value()?),
                        "intValue" | "int_value" => match items.next_value::<Value>()? {
                            Value::String(text) => {
                                text.parse().map(Any::Whole).unwrap_or(Any::Text(text))
                            }
                            other => Any::from(other),
                        },
                        "doubleValue" | "double_value" => Any::Real(items.next_value::<Real>()?.0),
                        "arrayValue" | "array_value" => Any::List(
                            items
                                .next_value::<Items>()?
                                .values
                                .into_iter()
                                .map(|item| item.0)
                                .collect(),
                        ),
                        "kvlistValue" | "kvlist_value" => {
                            Any::Map(items.next_value::<Fields>()?.values)
                        }
                        "bytesValue" | "bytes_value" => {
                            let bytes = Id(items.next_value()?).bytes().unwrap_or_default();
                            crate::text::bytes(&bytes)
                        }
                        _ => {
                            items.next_value::<IgnoredAny>()?;
                            value
                        }
                    };
                }
                Ok(AnyJson(value))
            }
        }
        from.deserialize_any(Typed)
    }
}

fn body<'de, D: Deserializer<'de>>(from: D) -> Result<Any, D::Error> {
    AnyJson::deserialize(from).map(|value| value.0)
}

/// True when a line or document may be OTLP. Only then is it worth a try.
pub fn looks_like(text: &str) -> bool {
    [
        "\"resourceSpans\"",
        "\"resourceLogs\"",
        "\"resourceMetrics\"",
        "\"resource_spans\"",
        "\"resource_logs\"",
        "\"resource_metrics\"",
    ]
    .iter()
    .any(|name| text.contains(name))
}

/// Reads one export. The error is where the text stops being OTLP.
pub fn read(text: &str, each: &mut Each<'_>) -> PackResult<Result<(), serde_json::Error>> {
    let export: Export = match serde_json::from_str(text) {
        Ok(export) => export,
        Err(error) => return Ok(Err(error)),
    };
    for group in export.resource_spans {
        let resource = Arc::new(group.resource.attributes);
        for group in group.groups {
            let origin = origin(&resource, group.scope);
            for span in group.records {
                each(&origin, Item::Span(span.into()))?;
            }
        }
    }
    for group in export.resource_logs {
        let resource = Arc::new(group.resource.attributes);
        for group in group.groups {
            let origin = origin(&resource, group.scope);
            for log in group.records {
                each(&origin, Item::Log(log.into()))?;
            }
        }
    }
    for group in export.resource_metrics {
        let resource = Arc::new(group.resource.attributes);
        for group in group.groups {
            let origin = origin(&resource, group.scope);
            for metric in group.records {
                each(&origin, Item::Metric(metric.into()))?;
            }
        }
    }
    Ok(Ok(()))
}

fn origin(resource: &Arc<Attributes>, scope: ScopeJson) -> Origin {
    Origin {
        resource: resource.clone(),
        scope: Arc::new(Scope {
            name: scope.name,
            version: scope.version,
            attributes: scope.attributes,
        }),
    }
}

impl From<SpanJson> for Span {
    fn from(span: SpanJson) -> Self {
        Self {
            trace: span.trace_id.trace(),
            id: span.span_id.span(),
            parent: span.parent_span_id.span(),
            name: span.name,
            kind: span.kind.0 as u8,
            start: span.start_time_unix_nano.0,
            end: span.end_time_unix_nano.0,
            attributes: span.attributes,
            events: span
                .events
                .into_iter()
                .map(|event| Event {
                    time: event.time_unix_nano.0,
                    name: event.name,
                    attributes: event.attributes,
                })
                .collect(),
            links: span
                .links
                .into_iter()
                .map(|link| Link {
                    trace: link.trace_id.trace(),
                    span: link.span_id.span(),
                    attributes: link.attributes,
                })
                .collect(),
            status: span.status.code.0 as u8,
            status_message: span.status.message,
            state: span.trace_state,
        }
    }
}

impl From<LogJson> for Log {
    fn from(log: LogJson) -> Self {
        Self {
            time: log.time_unix_nano.0,
            observed: log.observed_time_unix_nano.0,
            severity: log.severity_number.0 as u8,
            severity_text: log.severity_text,
            body: log.body,
            attributes: log.attributes,
            trace: log.trace_id.trace(),
            span: log.span_id.span(),
            event: log.event_name,
        }
    }
}

fn numbers(points: Vec<NumberJson>) -> Vec<Point<f64>> {
    points
        .into_iter()
        .map(|point| point.point(|point| point.as_double.or(point.as_int).unwrap_or_default().0))
        .collect()
}

fn larges(list: Vec<Large>) -> Vec<u64> {
    list.into_iter().map(|value| value.0).collect()
}

fn optional(value: Option<Real>) -> Option<f64> {
    value.map(|value| value.0)
}

impl From<RangeJson> for Range {
    fn from(range: RangeJson) -> Self {
        Self {
            offset: range.offset,
            counts: larges(range.bucket_counts),
        }
    }
}

impl From<MetricJson> for Metric {
    fn from(metric: MetricJson) -> Self {
        let data = if let Some(sum) = metric.sum {
            Data::Sum {
                counting: sum.counting(),
                rising: sum.is_monotonic,
                points: numbers(sum.data_points),
            }
        } else if let Some(histogram) = metric.histogram {
            let counting = histogram.counting();
            let points = histogram.data_points.into_iter().map(|point| {
                point.point(|point| Buckets {
                    count: point.count.0,
                    sum: optional(point.sum),
                    smallest: optional(point.min),
                    largest: optional(point.max),
                    bounds: point.explicit_bounds.iter().map(|bound| bound.0).collect(),
                    counts: larges(point.bucket_counts),
                })
            });
            Data::Histogram(points.collect(), counting)
        } else if let Some(histogram) = metric.exponential_histogram {
            let counting = histogram.counting();
            let points = histogram.data_points.into_iter().map(|point| {
                point.point(|point| Exponential {
                    count: point.count.0,
                    sum: optional(point.sum),
                    smallest: optional(point.min),
                    largest: optional(point.max),
                    scale: point.scale,
                    zeros: point.zero_count.0,
                    above: point.positive.into(),
                    below: point.negative.into(),
                })
            });
            Data::Exponential(points.collect(), counting)
        } else if let Some(summary) = metric.summary {
            let points = summary.data_points.into_iter().map(|point| {
                point.point(|point| Summary {
                    count: point.count.0,
                    sum: point.sum.unwrap_or_default().0,
                    quantiles: point
                        .quantile_values
                        .iter()
                        .map(|pair| (pair.quantile.0, pair.value.0))
                        .collect(),
                })
            });
            Data::Summary(points.collect())
        } else {
            Data::Gauge(numbers(
                metric
                    .gauge
                    .map(|gauge| gauge.data_points)
                    .unwrap_or_default(),
            ))
        };
        Self {
            name: metric.name,
            description: metric.description,
            unit: metric.unit,
            data,
        }
    }
}
