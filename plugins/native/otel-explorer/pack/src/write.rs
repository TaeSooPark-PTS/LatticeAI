//! Writes OTLP as JSON.

use serde_json::{json, Map, Value};

use crate::model::{
    Any, Attributes, Counting, Data, Item, Log, Metric, Origin, Point, Range, Span, SpanId, TraceId,
};

/// Records of one origin that go into one line, as the file exporter of the collector writes it.
pub struct Batch {
    origin: Origin,
    names: [&'static str; 3],
    records: String,
    count: usize,
}

const TRACES: [&str; 3] = ["resourceSpans", "scopeSpans", "spans"];
const LOGS: [&str; 3] = ["resourceLogs", "scopeLogs", "logRecords"];
const METRICS: [&str; 3] = ["resourceMetrics", "scopeMetrics", "metrics"];

fn names(item: &Item) -> [&'static str; 3] {
    match item {
        Item::Span(_) => TRACES,
        Item::Log(_) => LOGS,
        Item::Metric(_) => METRICS,
    }
}

impl Batch {
    pub fn new(origin: &Origin, first: &Item) -> Self {
        Self {
            origin: origin.clone(),
            names: names(first),
            records: String::new(),
            count: 0,
        }
    }

    /// False when the line is full or the item comes from somewhere else.
    pub fn takes(&self, origin: &Origin, item: &Item) -> bool {
        let same = std::sync::Arc::ptr_eq(&self.origin.resource, &origin.resource)
            && std::sync::Arc::ptr_eq(&self.origin.scope, &origin.scope);
        self.count < 512
            && self.records.len() < 1 << 20
            && self.names == names(item)
            && (same || self.origin == *origin)
    }

    pub fn add(&mut self, item: &Item) {
        let record = match item {
            Item::Span(span) => span_json(span),
            Item::Log(log) => log_json(log),
            Item::Metric(metric) => metric_json(metric),
        };
        if self.count > 0 {
            self.records.push(',');
        }
        self.records.push_str(&record.to_string());
        self.count += 1;
    }

    pub fn line(&self) -> String {
        let scope = compact(json!({
            "name": self.origin.scope.name,
            "version": self.origin.scope.version,
            "attributes": attributes_json(&self.origin.scope.attributes),
        }));
        let resource = compact(json!({"attributes": attributes_json(&self.origin.resource)}));
        let [groups, scoped, records] = self.names;
        format!(
            "{{\"{groups}\":[{{\"resource\":{resource},\"{scoped}\":[{{\"scope\":{scope},\"{records}\":[{}]}}]}}]}}",
            self.records
        )
    }
}

/// Leaves out what is empty, as OTLP does.
fn compact(value: Value) -> Value {
    let Value::Object(fields) = value else {
        return value;
    };
    let full = |value: &Value| match value {
        Value::Null => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        Value::Number(number) => number.as_u64() != Some(0),
        Value::Bool(_) => true,
    };
    Value::Object(
        fields
            .into_iter()
            .filter(|(_, value)| full(value))
            .collect(),
    )
}

fn large(value: u64) -> Value {
    if value == 0 {
        Value::Null
    } else {
        Value::String(value.to_string())
    }
}

fn trace_json(id: TraceId) -> String {
    if id.is_none() {
        String::new()
    } else {
        id.to_string()
    }
}

fn span_id_json(id: SpanId) -> String {
    if id.is_none() {
        String::new()
    } else {
        id.to_string()
    }
}

fn real_json(value: f64) -> Value {
    serde_json::Number::from_f64(value).map_or_else(|| json!(value.to_string()), Value::Number)
}

fn any_json(value: &Any) -> Value {
    match value {
        Any::Empty => json!({}),
        Any::Text(text) => json!({"stringValue": text}),
        Any::Flag(flag) => json!({"boolValue": flag}),
        Any::Whole(value) => json!({"intValue": value.to_string()}),
        Any::Real(value) => json!({"doubleValue": real_json(*value)}),
        Any::List(items) => {
            json!({"arrayValue": {"values": items.iter().map(any_json).collect::<Vec<_>>()}})
        }
        Any::Map(fields) => json!({"kvlistValue": {"values": attributes_json(fields)}}),
    }
}

fn attributes_json(attributes: &Attributes) -> Vec<Value> {
    attributes
        .iter()
        .map(|(key, value)| json!({"key": key, "value": any_json(value)}))
        .collect()
}

fn span_json(span: &Span) -> Value {
    let events: Vec<Value> = span
        .events
        .iter()
        .map(|event| {
            compact(json!({
                "timeUnixNano": large(event.time),
                "name": event.name,
                "attributes": attributes_json(&event.attributes),
            }))
        })
        .collect();
    let links: Vec<Value> = span
        .links
        .iter()
        .map(|link| {
            compact(json!({
                "traceId": trace_json(link.trace),
                "spanId": span_id_json(link.span),
                "attributes": attributes_json(&link.attributes),
            }))
        })
        .collect();
    compact(json!({
        "traceId": trace_json(span.trace),
        "spanId": span_id_json(span.id),
        "parentSpanId": span_id_json(span.parent),
        "traceState": span.state,
        "name": span.name,
        "kind": span.kind,
        "startTimeUnixNano": large(span.start),
        "endTimeUnixNano": large(span.end),
        "attributes": attributes_json(&span.attributes),
        "events": events,
        "links": links,
        "status": compact(json!({"code": span.status, "message": span.status_message})),
    }))
}

fn log_json(log: &Log) -> Value {
    compact(json!({
        "timeUnixNano": large(log.time),
        "observedTimeUnixNano": large(log.observed),
        "severityNumber": log.severity,
        "severityText": log.severity_text,
        "body": any_json(&log.body),
        "attributes": attributes_json(&log.attributes),
        "traceId": trace_json(log.trace),
        "spanId": span_id_json(log.span),
        "eventName": log.event,
    }))
}

fn point_json<T>(point: &Point<T>, more: Value) -> Value {
    let mut fields = Map::new();
    if let Value::Object(common) = compact(json!({
        "startTimeUnixNano": large(point.start),
        "timeUnixNano": large(point.time),
        "attributes": attributes_json(&point.attributes),
    })) {
        fields.extend(common);
    }
    if let Value::Object(more) = more {
        fields.extend(more.into_iter().filter(|(_, value)| !value.is_null()));
    }
    Value::Object(fields)
}

fn texts(list: &[u64]) -> Vec<String> {
    list.iter().map(u64::to_string).collect()
}

fn range_json(range: &Range) -> Value {
    json!({"offset": range.offset, "bucketCounts": texts(&range.counts)})
}

fn metric_json(metric: &Metric) -> Value {
    let number = |counting: Counting| match counting {
        Counting::Delta => 1,
        Counting::Cumulative => 2,
    };
    let reals = |value: Option<f64>| value.map(real_json);
    let numbers = |points: &[Point<f64>]| -> Vec<Value> {
        points
            .iter()
            .map(|point| point_json(point, json!({"asDouble": real_json(point.value)})))
            .collect()
    };
    let (kind, data) = match &metric.data {
        Data::Gauge(points) => ("gauge", json!({"dataPoints": numbers(points)})),
        Data::Sum {
            points,
            counting,
            rising,
        } => (
            "sum",
            json!({
                "dataPoints": numbers(points),
                "aggregationTemporality": number(*counting),
                "isMonotonic": rising,
            }),
        ),
        Data::Histogram(points, counting) => {
            let points: Vec<Value> = points
                .iter()
                .map(|point| {
                    let value = &point.value;
                    let bounds: Vec<Value> = value.bounds.iter().map(|b| real_json(*b)).collect();
                    point_json(
                        point,
                        json!({
                            "count": value.count.to_string(), "sum": reals(value.sum),
                            "min": reals(value.smallest), "max": reals(value.largest),
                            "bucketCounts": texts(&value.counts), "explicitBounds": bounds,
                        }),
                    )
                })
                .collect();
            (
                "histogram",
                json!({"dataPoints": points, "aggregationTemporality": number(*counting)}),
            )
        }
        Data::Exponential(points, counting) => {
            let points: Vec<Value> = points
                .iter()
                .map(|point| {
                    let value = &point.value;
                    point_json(
                        point,
                        json!({
                            "count": value.count.to_string(), "sum": reals(value.sum),
                            "min": reals(value.smallest), "max": reals(value.largest),
                            "scale": value.scale, "zeroCount": value.zeros.to_string(),
                            "positive": range_json(&value.above),
                            "negative": range_json(&value.below),
                        }),
                    )
                })
                .collect();
            (
                "exponentialHistogram",
                json!({"dataPoints": points, "aggregationTemporality": number(*counting)}),
            )
        }
        Data::Summary(points) => {
            let points: Vec<Value> = points
                .iter()
                .map(|point| {
                    let pairs: Vec<Value> = point
                        .value
                        .quantiles
                        .iter()
                        .map(|(at, value)| {
                            json!({"quantile": real_json(*at), "value": real_json(*value)})
                        })
                        .collect();
                    point_json(
                        point,
                        json!({
                            "count": point.value.count.to_string(),
                            "sum": real_json(point.value.sum),
                            "quantileValues": pairs,
                        }),
                    )
                })
                .collect();
            ("summary", json!({"dataPoints": points}))
        }
    };
    compact(json!({
        "name": metric.name,
        "description": metric.description,
        "unit": metric.unit,
        kind: data,
    }))
}
