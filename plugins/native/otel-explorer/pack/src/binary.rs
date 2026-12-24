//! OTLP as protobuf.

use std::sync::Arc;

use lattice_pack_sdk::{PackError, PackResult};

use crate::model::{
    Any, Attributes, Buckets, Counting, Data, Each, Event, Exponential, Item, Link, Log, Metric,
    Origin, Point, Range, Scope, Span, SpanId, Summary, TraceId,
};
use crate::wire::{fields, Damaged, Field, Read, DEEPEST};

/// What a message holds. The outer layers of all three look the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Traces,
    Logs,
    Metrics,
}

/// Finds out what a message holds from the shape of its first record.
///
/// `None` means that it is not OTLP, or that it is empty.
pub fn signal(message: &[u8]) -> Option<Signal> {
    let mut found = None;
    each_record(message, &mut |_, record| {
        if found.is_none() {
            found = Some(shape(record)?);
        }
        Ok(())
    })
    .ok()?;
    found
}

fn shape(record: &[u8]) -> Read<Signal> {
    let mut all = fields(record);
    let mut named = false;
    while let Some((number, field)) = all.next()? {
        match (number, field) {
            (7 | 8, Field::Eight(_)) | (6, Field::Varint(_)) => return Ok(Signal::Traces),
            (1 | 11, Field::Eight(_)) | (2, Field::Varint(_)) => return Ok(Signal::Logs),
            (1, Field::Bytes(_)) => named = true,
            _ => {}
        }
    }
    Ok(if named { Signal::Metrics } else { Signal::Logs })
}

/// The raw spans, records or metrics of a message with where they come from.
fn each_record<'a>(
    message: &'a [u8],
    each: &mut dyn FnMut(&Origin, &'a [u8]) -> Read<()>,
) -> Read<()> {
    let mut groups = fields(message);
    while let Some((number, group)) = groups.next()? {
        // WHY: the answer of an exporter has a field 2, which says how much was refused.
        if number != 1 {
            continue;
        }
        let group = group.bytes()?;
        let mut origin = Origin::default();
        let mut parts = fields(group);
        while let Some((number, part)) = parts.next()? {
            if number == 1 {
                origin.resource = Arc::new(attributes(part.bytes()?, 1)?);
            }
        }
        let mut parts = fields(group);
        while let Some((number, part)) = parts.next()? {
            // WHY: before 2022 the field was number 1000 of the same group and is read no more.
            if number != 2 {
                continue;
            }
            let part = part.bytes()?;
            origin.scope = Arc::new(scope(part)?);
            let mut records = fields(part);
            while let Some((number, record)) = records.next()? {
                if number == 2 {
                    each(&origin, record.bytes()?)?;
                }
            }
        }
    }
    Ok(())
}

fn scope(group: &[u8]) -> Read<Scope> {
    let mut scope = Scope::default();
    let mut parts = fields(group);
    while let Some((number, part)) = parts.next()? {
        if number != 1 {
            continue;
        }
        let part = part.bytes()?;
        let mut all = fields(part);
        while let Some((number, field)) = all.next()? {
            match number {
                1 => scope.name = field.text()?,
                2 => scope.version = field.text()?,
                _ => {}
            }
        }
        scope.attributes = attributes(part, 3)?;
    }
    Ok(scope)
}

/// Reads all spans, records or metrics of a message.
pub fn read(message: &[u8], signal: Signal, name: &str, each: &mut Each<'_>) -> PackResult<()> {
    let mut stopped = None;
    let read = each_record(message, &mut |origin, record| {
        let item = match signal {
            Signal::Traces => Item::Span(span(record)?),
            Signal::Logs => Item::Log(log(record)?),
            Signal::Metrics => Item::Metric(metric(record)?),
        };
        each(origin, item).map_err(|error| {
            stopped = Some(error);
            Damaged
        })
    });
    match (read, stopped) {
        (Ok(()), _) => Ok(()),
        (Err(_), Some(error)) => Err(error),
        (Err(_), None) => Err(PackError::invalid(format!(
            "`{name}` is damaged: it is not complete OTLP protobuf"
        ))),
    }
}

/// The attributes that a message holds in this field.
fn attributes(message: &[u8], wanted: u64) -> Read<Attributes> {
    let mut list = Vec::new();
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        if number == wanted {
            list.push(attribute(field.bytes()?, 0)?);
        }
    }
    Ok(list)
}

fn attribute(message: &[u8], depth: u32) -> Read<(String, Any)> {
    let mut pair = (String::new(), Any::Empty);
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => pair.0 = field.text()?,
            2 => pair.1 = any(field.bytes()?, depth)?,
            _ => {}
        }
    }
    Ok(pair)
}

fn any(message: &[u8], depth: u32) -> Read<Any> {
    if depth > DEEPEST {
        return Err(Damaged);
    }
    let mut value = Any::Empty;
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        value = match number {
            1 => Any::Text(field.text()?),
            2 => Any::Flag(field.number()? != 0),
            3 => Any::Whole(field.number()? as i64),
            4 => Any::Real(field.real()?),
            5 => {
                let mut items = Vec::new();
                let mut all = fields(field.bytes()?);
                while let Some((number, field)) = all.next()? {
                    if number == 1 {
                        items.push(any(field.bytes()?, depth + 1)?);
                    }
                }
                Any::List(items)
            }
            6 => {
                let mut pairs = Vec::new();
                let mut all = fields(field.bytes()?);
                while let Some((number, field)) = all.next()? {
                    if number == 1 {
                        pairs.push(attribute(field.bytes()?, depth + 1)?);
                    }
                }
                Any::Map(pairs)
            }
            7 => crate::text::bytes(field.bytes()?),
            _ => value,
        };
    }
    Ok(value)
}

fn trace_id(field: Field<'_>) -> Read<TraceId> {
    let bytes = field.bytes()?;
    Ok(TraceId(match bytes.len() {
        16 => bytes.iter().fold(0, |id, byte| id << 8 | u128::from(*byte)),
        0 => 0,
        _ => return Err(Damaged),
    }))
}

fn span_id(field: Field<'_>) -> Read<SpanId> {
    let bytes = field.bytes()?;
    Ok(SpanId(match bytes.len() {
        8 => bytes.iter().fold(0, |id, byte| id << 8 | u64::from(*byte)),
        0 => 0,
        _ => return Err(Damaged),
    }))
}

fn span(message: &[u8]) -> Read<Span> {
    let mut span = Span {
        attributes: attributes(message, 9)?,
        ..Span::default()
    };
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => span.trace = trace_id(field)?,
            2 => span.id = span_id(field)?,
            3 => span.state = field.text()?,
            4 => span.parent = span_id(field)?,
            5 => span.name = field.text()?,
            6 => span.kind = field.number()? as u8,
            7 => span.start = field.number()?,
            8 => span.end = field.number()?,
            11 => span.events.push(event(field.bytes()?)?),
            13 => span.links.push(link(field.bytes()?)?),
            15 => {
                let mut all = fields(field.bytes()?);
                while let Some((number, field)) = all.next()? {
                    match number {
                        2 => span.status_message = field.text()?,
                        3 => span.status = field.number()? as u8,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(span)
}

fn event(message: &[u8]) -> Read<Event> {
    let mut event = Event {
        attributes: attributes(message, 3)?,
        ..Event::default()
    };
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => event.time = field.number()?,
            2 => event.name = field.text()?,
            _ => {}
        }
    }
    Ok(event)
}

fn link(message: &[u8]) -> Read<Link> {
    let mut link = Link {
        attributes: attributes(message, 4)?,
        ..Link::default()
    };
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => link.trace = trace_id(field)?,
            2 => link.span = span_id(field)?,
            _ => {}
        }
    }
    Ok(link)
}

fn log(message: &[u8]) -> Read<Log> {
    let mut log = Log {
        attributes: attributes(message, 6)?,
        ..Log::default()
    };
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => log.time = field.number()?,
            2 => log.severity = field.number()? as u8,
            3 => log.severity_text = field.text()?,
            5 => log.body = any(field.bytes()?, 0)?,
            9 => log.trace = trace_id(field)?,
            10 => log.span = span_id(field)?,
            11 => log.observed = field.number()?,
            12 => log.event = field.text()?,
            _ => {}
        }
    }
    Ok(log)
}

fn metric(message: &[u8]) -> Read<Metric> {
    let mut metric = Metric::default();
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => metric.name = field.text()?,
            2 => metric.description = field.text()?,
            3 => metric.unit = field.text()?,
            5 => metric.data = Data::Gauge(points(field.bytes()?, number_point)?.0),
            7 => {
                let body = field.bytes()?;
                let (points, counting) = points(body, number_point)?;
                let mut rising = false;
                let mut all = fields(body);
                while let Some((number, field)) = all.next()? {
                    if number == 3 {
                        rising = field.number()? != 0;
                    }
                }
                metric.data = Data::Sum {
                    points,
                    counting,
                    rising,
                };
            }
            9 => {
                let (points, counting) = points(field.bytes()?, buckets)?;
                metric.data = Data::Histogram(points, counting);
            }
            10 => {
                let (points, counting) = points(field.bytes()?, exponential)?;
                metric.data = Data::Exponential(points, counting);
            }
            11 => metric.data = Data::Summary(points(field.bytes()?, summary)?.0),
            _ => {}
        }
    }
    Ok(metric)
}

fn points<T>(
    message: &[u8],
    point: fn(&[u8]) -> Read<Point<T>>,
) -> Read<(Vec<Point<T>>, Counting)> {
    let mut list = Vec::new();
    let mut counting = Counting::default();
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => list.push(point(field.bytes()?)?),
            2 => counting = Counting::from_number(field.number()?),
            _ => {}
        }
    }
    Ok((list, counting))
}

fn number_point(message: &[u8]) -> Read<Point<f64>> {
    let mut point = Point {
        attributes: attributes(message, 7)?,
        ..Point::default()
    };
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            2 => point.start = field.number()?,
            3 => point.time = field.number()?,
            4 => point.value = field.real()?,
            6 => point.value = field.number()? as i64 as f64,
            _ => {}
        }
    }
    Ok(point)
}

fn buckets(message: &[u8]) -> Read<Point<Buckets>> {
    let mut point = Point {
        attributes: attributes(message, 9)?,
        ..Point::default()
    };
    let value: &mut Buckets = &mut point.value;
    let mut bounds = Vec::new();
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            2 => point.start = field.number()?,
            3 => point.time = field.number()?,
            4 => value.count = field.number()?,
            5 => value.sum = Some(field.real()?),
            6 => field.add_eights(&mut value.counts)?,
            7 => field.add_eights(&mut bounds)?,
            11 => value.smallest = Some(field.real()?),
            12 => value.largest = Some(field.real()?),
            _ => {}
        }
    }
    value.bounds = bounds.into_iter().map(f64::from_bits).collect();
    Ok(point)
}

fn exponential(message: &[u8]) -> Read<Point<Exponential>> {
    let mut point = Point {
        attributes: attributes(message, 1)?,
        ..Point::default()
    };
    let value: &mut Exponential = &mut point.value;
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            2 => point.start = field.number()?,
            3 => point.time = field.number()?,
            4 => value.count = field.number()?,
            5 => value.sum = Some(field.real()?),
            6 => value.scale = field.folded()?,
            7 => value.zeros = field.number()?,
            8 => value.above = range(field.bytes()?)?,
            9 => value.below = range(field.bytes()?)?,
            12 => value.smallest = Some(field.real()?),
            13 => value.largest = Some(field.real()?),
            _ => {}
        }
    }
    Ok(point)
}

fn range(message: &[u8]) -> Read<Range> {
    let mut range = Range::default();
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            1 => range.offset = field.folded()?,
            2 => field.add_varints(&mut range.counts)?,
            _ => {}
        }
    }
    Ok(range)
}

fn summary(message: &[u8]) -> Read<Point<Summary>> {
    let mut point = Point {
        attributes: attributes(message, 7)?,
        ..Point::default()
    };
    let value: &mut Summary = &mut point.value;
    let mut all = fields(message);
    while let Some((number, field)) = all.next()? {
        match number {
            2 => point.start = field.number()?,
            3 => point.time = field.number()?,
            4 => value.count = field.number()?,
            5 => value.sum = field.real()?,
            6 => {
                let mut pair = (0.0, 0.0);
                let mut all = fields(field.bytes()?);
                while let Some((number, field)) = all.next()? {
                    match number {
                        1 => pair.0 = field.real()?,
                        2 => pair.1 = field.real()?,
                        _ => {}
                    }
                }
                value.quantiles.push(pair);
            }
            _ => {}
        }
    }
    Ok(point)
}
