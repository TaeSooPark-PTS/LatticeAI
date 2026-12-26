//! Lists metrics and turns their points into series over time.

use std::collections::{BTreeMap, HashMap, HashSet};

use lattice_pack_sdk::{ErrorCode, Host, Outcome, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bars::{Add, Bars, Shown};
use crate::buckets::{of_buckets, of_exponential, Spread};
use crate::clock::utc;
use crate::filter::{Filter, FilterInput};
use crate::input::{Reader, Source};
use crate::mask::Masked;
use crate::model::{find, real, Attributes, Counting, Data, Item, Metric, Origin, Point, Summary};

/// Points of one metric that are kept.
const MOST: usize = 2_000_000;
/// Numbers of all histogram buckets that are kept.
const MOST_BUCKETS: usize = 8_000_000;
const MOST_GROUPS: usize = 100;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    filter: FilterInput,
    /// The metric to look at. All metrics are listed without it.
    name: Option<String>,
    group_by: Vec<String>,
    quantiles: Vec<f64>,
    bars: usize,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            filter: FilterInput::default(),
            name: None,
            group_by: Vec::new(),
            quantiles: vec![0.5, 0.95, 0.99],
            bars: 60,
        }
    }
}

#[derive(Serialize)]
struct ListOutput<'a> {
    sources: &'a [Source],
    masked: Vec<Masked>,
    metrics: Vec<MetricItem>,
}

#[derive(Serialize)]
struct MetricItem {
    name: String,
    kind: &'static str,
    unit: String,
    description: String,
    services: Vec<String>,
    attributes: Vec<String>,
    series: usize,
    points: usize,
    first: Option<String>,
    last: Option<String>,
}

#[derive(Serialize)]
struct SeriesOutput<'a> {
    sources: &'a [Source],
    masked: Vec<Masked>,
    name: String,
    kind: &'static str,
    unit: String,
    description: String,
    /// What `value` in the bars stands for.
    shows: &'static str,
    points: usize,
    series: usize,
    groups: Vec<GroupItem>,
    /// Groups that are not shown, since there are more than 100.
    groups_left_out: usize,
    /// Restarts of programs that were seen in counters.
    restarts: usize,
}

#[derive(Serialize)]
struct GroupItem {
    group: BTreeMap<String, Value>,
    series: usize,
    total: Shape,
    over_time: Shown<Shape>,
}

/// What is known about a time, whatever the kind of the metric is.
#[derive(Serialize)]
struct Shape {
    /// The increase of a counter, or the average of a gauge.
    value: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    per_second: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    average: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quantiles: Option<BTreeMap<String, Value>>,
}

/// What a bar counts.
#[derive(Debug, Clone, Default)]
struct Sample {
    sum: f64,
    points: u64,
    smallest: Option<f64>,
    largest: Option<f64>,
    spread: Option<Box<Spread>>,
}

impl Add for Sample {
    fn add(&mut self, other: Self) {
        self.sum += other.sum;
        self.points += other.points;
        self.smallest = lower(self.smallest, other.smallest);
        self.largest = higher(self.largest, other.largest);
        match (&mut self.spread, other.spread) {
            (Some(own), Some(other)) => own.add(*other),
            (own @ None, other) => *own = other,
            _ => {}
        }
    }
}

pub fn lower(one: Option<f64>, other: Option<f64>) -> Option<f64> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.min(other)),
        (one, other) => one.or(other),
    }
}

pub fn higher(one: Option<f64>, other: Option<f64>) -> Option<f64> {
    match (one, other) {
        (Some(one), Some(other)) => Some(one.max(other)),
        (one, other) => one.or(other),
    }
}

fn kind(data: &Data) -> &'static str {
    match data {
        Data::Gauge(_) => "gauge",
        Data::Sum { rising: true, .. } => "counter",
        Data::Sum { .. } => "up_down_counter",
        Data::Histogram(..) => "histogram",
        Data::Exponential(..) => "exponential_histogram",
        Data::Summary(_) => "summary",
    }
}

pub fn metrics(host: &dyn Host, request: &Request, input: &Input) -> PackResult<Outcome> {
    let mut reader = Reader::new(host, request)?;
    let filter = input.filter.ready(reader.clock)?;
    match &input.name {
        None => list(&mut reader, &filter),
        Some(name) => series(
            &mut reader,
            &filter,
            input,
            name,
            request.utc_offset_minutes,
        ),
    }
}

/// Calls with the attributes and the time of every point.
fn each_point(data: &Data, each: &mut dyn FnMut(&Attributes, u64)) {
    fn go<T>(points: &[Point<T>], each: &mut dyn FnMut(&Attributes, u64)) {
        for point in points {
            each(&point.attributes, point.time);
        }
    }
    match data {
        Data::Gauge(points) | Data::Sum { points, .. } => go(points, each),
        Data::Histogram(points, _) => go(points, each),
        Data::Exponential(points, _) => go(points, each),
        Data::Summary(points) => go(points, each),
    }
}

/// A name for a series that does not depend on the order of its attributes.
fn series_key(origin: &Origin, attributes: &Attributes) -> String {
    let mut parts: Vec<String> = attributes
        .iter()
        .map(|(name, value)| format!("{name}\u{1}{value}"))
        .collect();
    parts.sort_unstable();
    let mut resource: Vec<String> = origin
        .resource
        .iter()
        .map(|(name, value)| format!("{name}\u{1}{value}"))
        .collect();
    resource.sort_unstable();
    format!(
        "{}\u{3}{}\u{3}{}",
        resource.join("\u{2}"),
        origin.scope.name,
        parts.join("\u{2}")
    )
}

#[derive(Default)]
struct Listed {
    unit: String,
    description: String,
    services: Vec<String>,
    attributes: Vec<String>,
    series: HashSet<u64>,
    points: usize,
    first: u64,
    last: u64,
}

fn hash(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn list(reader: &mut Reader<'_>, filter: &Filter) -> PackResult<Outcome> {
    let mut found: BTreeMap<(String, &'static str), Listed> = BTreeMap::new();
    reader.read(&mut |_, origin, item| {
        let Item::Metric(metric) = item else {
            return Ok(());
        };
        let listed = found
            .entry((metric.name.clone(), kind(&metric.data)))
            .or_default();
        each_point(&metric.data, &mut |attributes, time| {
            if !filter.in_time(time) || !filter.fits(origin, attributes) {
                return;
            }
            if listed.points == 0 {
                listed.unit.clone_from(&metric.unit);
                listed.description.clone_from(&metric.description);
            }
            let service = origin.service();
            if listed.services.len() < 50 && !listed.services.iter().any(|one| one == service) {
                listed.services.push(service.to_string());
            }
            for (name, _) in attributes {
                if listed.attributes.len() < 50 && !listed.attributes.contains(name) {
                    listed.attributes.push(name.clone());
                }
            }
            if listed.series.len() < 1_000_000 {
                listed.series.insert(hash(&series_key(origin, attributes)));
            }
            listed.points += 1;
            listed.first = if listed.first == 0 {
                time
            } else {
                listed.first.min(time)
            };
            listed.last = listed.last.max(time);
        });
        Ok(())
    })?;
    let metrics = found
        .into_iter()
        .filter(|(_, listed)| listed.points > 0)
        .take(5_000)
        .map(|((name, kind), listed)| MetricItem {
            name,
            kind,
            unit: listed.unit,
            description: listed.description,
            services: listed.services,
            attributes: listed.attributes,
            series: listed.series.len(),
            points: listed.points,
            first: utc(listed.first),
            last: utc(listed.last),
        })
        .collect();
    Outcome::of(&ListOutput {
        masked: reader.masked(),
        sources: &reader.sources,
        metrics,
    })
}

/// A point of a series, small enough to keep many.
enum Reading {
    Number(f64),
    Spread(Box<Spread>),
    Summary(Box<Summary>),
}

struct Moment {
    start: u64,
    time: u64,
    reading: Reading,
}

struct Series {
    group: usize,
    counting: Counting,
    moments: Vec<Moment>,
}

struct Collected {
    head: Option<Metric>,
    series: HashMap<String, Series>,
    groups: Vec<(BTreeMap<String, Value>, usize)>,
    by_name: HashMap<String, usize>,
    points: usize,
    buckets: usize,
}

impl Collected {
    fn take<T>(
        &mut self,
        origin: &Origin,
        points: Vec<Point<T>>,
        (filter, group_by, counting): (&Filter, &[String], Counting),
        form: impl Fn(T) -> Reading,
    ) -> PackResult<()> {
        for point in points {
            if !filter.in_time(point.time) || !filter.fits(origin, &point.attributes) {
                continue;
            }
            self.points += 1;
            let reading = form(point.value);
            if let Reading::Spread(spread) = &reading {
                self.buckets += spread.size();
            }
            if self.points > MOST || self.buckets > MOST_BUCKETS {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    "this metric has too many points; choose a shorter time or a service with `filter`",
                )
                .at("/filter"));
            }
            let key = series_key(origin, &point.attributes);
            let series = match self.series.get_mut(&key) {
                Some(series) => series,
                None => {
                    let mut group = BTreeMap::new();
                    for name in group_by {
                        let names = [name.as_str()];
                        let value = find(&point.attributes, &names)
                            .or_else(|| find(&origin.resource, &names));
                        group.insert(
                            name.clone(),
                            value.map_or(Value::Null, |value| value.json()),
                        );
                    }
                    let name = Value::from_iter(group.clone()).to_string();
                    let next = self.groups.len();
                    let place = *self.by_name.entry(name).or_insert(next);
                    if place == next {
                        self.groups.push((group, 0));
                    }
                    self.groups[place].1 += 1;
                    self.series.entry(key).or_insert(Series {
                        group: place,
                        counting,
                        moments: Vec::new(),
                    })
                }
            };
            series.moments.push(Moment {
                start: point.start,
                time: point.time,
                reading,
            });
        }
        Ok(())
    }
}

fn series(
    reader: &mut Reader<'_>,
    filter: &Filter,
    input: &Input,
    name: &str,
    offset: i32,
) -> PackResult<Outcome> {
    if input
        .quantiles
        .iter()
        .any(|share| !(0.0..=1.0).contains(share))
    {
        return Err(PackError::invalid("quantiles are between 0 and 1").at("/quantiles"));
    }
    let mut all = Collected {
        head: None,
        series: HashMap::new(),
        groups: Vec::new(),
        by_name: HashMap::new(),
        points: 0,
        buckets: 0,
    };
    let by = input.group_by.as_slice();
    reader.read(&mut |_, origin, item| {
        let Item::Metric(metric) = item else {
            return Ok(());
        };
        if metric.name != name {
            return Ok(());
        }
        let head = all.head.get_or_insert_with(|| Metric {
            data: match &metric.data {
                Data::Sum {
                    counting, rising, ..
                } => Data::Sum {
                    points: Vec::new(),
                    counting: *counting,
                    rising: *rising,
                },
                Data::Gauge(_) => Data::Gauge(Vec::new()),
                Data::Histogram(_, counting) => Data::Histogram(Vec::new(), *counting),
                Data::Exponential(_, counting) => Data::Exponential(Vec::new(), *counting),
                Data::Summary(_) => Data::Summary(Vec::new()),
            },
            ..metric.clone()
        });
        if kind(&head.data) != kind(&metric.data) {
            return Err(PackError::unsupported(format!(
                "this metric is a {} in one place and a {} in another; choose a service with `filter`",
                kind(&head.data),
                kind(&metric.data)
            ))
            .at("/filter"));
        }
        match metric.data {
            Data::Gauge(points) => {
                all.take(origin, points, (filter, by, Counting::Cumulative), Reading::Number)
            }
            Data::Sum {
                points, counting, ..
            } => all.take(origin, points, (filter, by, counting), Reading::Number),
            Data::Histogram(points, counting) => {
                all.take(origin, points, (filter, by, counting), |value| {
                    Reading::Spread(Box::new(of_buckets(&value)))
                })
            }
            Data::Exponential(points, counting) => {
                all.take(origin, points, (filter, by, counting), |value| {
                    Reading::Spread(Box::new(of_exponential(&value)))
                })
            }
            Data::Summary(points) => {
                all.take(origin, points, (filter, by, Counting::Cumulative), |value| {
                    Reading::Summary(Box::new(value))
                })
            }
        }
    })?;
    let head = match all.head.take() {
        Some(head) if all.points > 0 => head,
        _ => {
            return Err(
                PackError::new(ErrorCode::NotFound, "there are no points of this metric")
                    .at("/name"),
            )
        }
    };
    show(reader, input, head, all, (filter.from, offset))
}

fn show(
    reader: &Reader<'_>,
    input: &Input,
    head: Metric,
    all: Collected,
    (from, offset): (u64, i32),
) -> PackResult<Outcome> {
    let level = match &head.data {
        Data::Gauge(_) => true,
        Data::Sum {
            rising, counting, ..
        } => !rising && *counting != Counting::Delta,
        _ => false,
    };
    let count = all.series.len();
    let mut sorted: Vec<(String, Series)> = all.series.into_iter().collect();
    sorted.sort_by(|one, other| one.0.cmp(&other.0));
    let apart = if level { 0 } else { typical_distance(&sorted) };
    let mut groups: Vec<(Sample, Bars<Sample>, Quantiles)> = all
        .groups
        .iter()
        .map(|_| {
            (
                Sample::default(),
                Bars::new(input.bars, offset).at_least(apart),
                Quantiles::default(),
            )
        })
        .collect();
    let (mut restarts, mut covered) = (0, vec![(u64::MAX, 0); groups.len()]);
    for (_, mut series) in sorted {
        series.moments.sort_by_key(|moment| moment.time);
        series.moments.dedup_by_key(|moment| moment.time);
        let (total, bars, quantiles) = &mut groups[series.group];
        let single = all.groups[series.group].1 == 1;
        let span = &mut covered[series.group];
        let mut before: Option<Moment> = None;
        let lone = series.moments.len() == 1;
        for moment in series.moments {
            let (sample, restarted) = if level {
                (number(&moment), false)
            } else {
                // WHY: what was counted long before the first point would look like a peak there.
                let new = moment.start > 0
                    && moment.start >= from
                    && (lone
                        || moment.time.saturating_sub(moment.start)
                            <= apart.saturating_mul(3).max(JUST_STARTED));
                increase(before.as_ref(), &moment, series.counting, new)
            };
            restarts += usize::from(restarted);
            if let Reading::Summary(summary) = &moment.reading {
                if single {
                    quantiles.take(moment.time, summary);
                }
            }
            if let Some(sample) = sample {
                let from = match &before {
                    Some(before) if !restarted => before.time,
                    _ if moment.start > 0 => moment.start,
                    _ => moment.time,
                };
                span.0 = span.0.min(from);
                span.1 = span.1.max(moment.time);
                total.add(sample.clone());
                bars.add(moment.time, sample);
            }
            before = Some(moment);
        }
    }
    let shares = &input.quantiles;
    let left_out = groups.len().saturating_sub(MOST_GROUPS);
    let mut items: Vec<GroupItem> = groups
        .into_iter()
        .zip(all.groups)
        .zip(covered)
        .map(
            |(((total, bars, quantiles), (group, series)), (from, to))| {
                let seconds = to.saturating_sub(from) as f64 / 1e9;
                let mut whole = shape(total, level, (seconds > 0.0).then_some(seconds), shares);
                if whole.quantiles.is_none() {
                    whole.quantiles = quantiles.last(shares);
                }
                let width = bars.width_seconds();
                GroupItem {
                    group,
                    series,
                    total: whole,
                    over_time: bars.show_as(|sample| shape(sample, level, Some(width), shares)),
                }
            },
        )
        .collect();
    items.sort_by(|one, other| {
        let value = |item: &GroupItem| item.total.value.as_f64().unwrap_or(f64::MIN);
        value(other).total_cmp(&value(one))
    });
    items.truncate(MOST_GROUPS);
    Outcome::of(&SeriesOutput {
        masked: reader.masked(),
        sources: &reader.sources,
        kind: kind(&head.data),
        shows: match (&head.data, level) {
            (_, true) => "average",
            (Data::Sum { .. }, _) => "increase",
            _ => "sum",
        },
        name: head.name,
        unit: head.unit,
        description: head.description,
        points: all.points,
        series: count,
        groups: items,
        groups_left_out: left_out,
        restarts,
    })
}

/// A program that began so shortly before its first point is seen from its beginning. Exporters
/// send every minute.
const JUST_STARTED: u64 = 90_000_000_000;

/// How far the points of a series are apart most of the time.
///
/// Bars that are narrower would show peaks and gaps that never were.
fn typical_distance(all: &[(String, Series)]) -> u64 {
    let mut distances: Vec<u64> = Vec::new();
    for (_, series) in all.iter().take(1_000) {
        let mut times: Vec<u64> = series.moments.iter().map(|moment| moment.time).collect();
        times.sort_unstable();
        distances.extend(
            times
                .windows(2)
                .take(1_000)
                .map(|pair| pair[1] - pair[0])
                .filter(|distance| *distance > 0),
        );
    }
    let middle = distances.len() / 2;
    if distances.is_empty() {
        return 0;
    }
    *distances.select_nth_unstable(middle).1
}

/// The quantiles that a summary brings along; they cannot be put together.
#[derive(Default)]
struct Quantiles {
    time: u64,
    values: Vec<(f64, f64)>,
}

impl Quantiles {
    fn take(&mut self, time: u64, summary: &Summary) {
        if time >= self.time {
            self.time = time;
            self.values.clone_from(&summary.quantiles);
        }
    }

    fn last(&self, shares: &[f64]) -> Option<BTreeMap<String, Value>> {
        let found: BTreeMap<String, Value> = self
            .values
            .iter()
            .filter(|(share, _)| shares.iter().any(|wanted| (wanted - share).abs() < 1e-9))
            .map(|(share, value)| (share_name(*share), real(*value)))
            .collect();
        (!found.is_empty()).then_some(found)
    }
}

/// `p95` for 0.95.
fn share_name(share: f64) -> String {
    format!("p{}", (share * 1e6).round() / 1e4)
}

fn number(moment: &Moment) -> Option<Sample> {
    match moment.reading {
        Reading::Number(value) if value.is_finite() => Some(Sample {
            sum: value,
            points: 1,
            smallest: Some(value),
            largest: Some(value),
            spread: None,
        }),
        _ => None,
    }
}

/// What came since the point before, and whether the program started anew in between.
///
/// `new` says that a first point counts from its own start.
fn increase(
    before: Option<&Moment>,
    now: &Moment,
    counting: Counting,
    new: bool,
) -> (Option<Sample>, bool) {
    let same_run = |before: &Moment| {
        now.start == 0 || before.start == 0 || now.start == before.start || now.start < before.time
    };
    let fresh = counting == Counting::Delta || (before.is_none() && new);
    match (
        &now.reading,
        before.map(|before| (&before.reading, same_run(before))),
    ) {
        (Reading::Number(value), before) => {
            let sum = match before {
                _ if fresh => Some((*value, false)),
                None => None,
                Some((Reading::Number(old), true)) if value >= old => Some((value - old, false)),
                Some(_) => Some((*value, true)),
            };
            let Some((sum, restarted)) = sum else {
                return (None, false);
            };
            let sample = sum.is_finite().then(|| Sample {
                sum,
                points: 1,
                ..Sample::default()
            });
            (sample, restarted)
        }
        (Reading::Spread(spread), before) => {
            let (spread, restarted) = match before {
                _ if fresh => (Spread::clone(spread), false),
                None => return (None, false),
                Some((Reading::Spread(old), true)) => match spread.minus(old) {
                    Some(more) => (more, false),
                    None => (Spread::clone(spread), true),
                },
                Some(_) => (Spread::clone(spread), true),
            };
            let sample = Sample {
                sum: spread.sum,
                points: 1,
                smallest: spread.smallest,
                largest: spread.largest,
                spread: Some(Box::new(spread)),
            };
            (Some(sample), restarted)
        }
        (Reading::Summary(summary), before) => {
            let (count, sum, restarted) = match before {
                _ if fresh => (summary.count, summary.sum, false),
                None => return (None, false),
                Some((Reading::Summary(old), true)) if summary.count >= old.count => {
                    (summary.count - old.count, summary.sum - old.sum, false)
                }
                Some(_) => (summary.count, summary.sum, true),
            };
            let sample = Sample {
                sum,
                points: 1,
                spread: Some(Box::new(Spread::only(count, sum))),
                ..Sample::default()
            };
            (Some(sample), restarted)
        }
    }
}

fn shape(sample: Sample, level: bool, seconds: Option<f64>, shares: &[f64]) -> Shape {
    let some = |value: Option<f64>| value.map(real);
    if level {
        return Shape {
            value: real(sample.sum / sample.points.max(1) as f64),
            per_second: None,
            min: some(sample.smallest),
            max: some(sample.largest),
            count: None,
            average: None,
            quantiles: None,
        };
    }
    let spread = sample.spread;
    let rate = spread
        .as_ref()
        .map_or(sample.sum, |spread| spread.count as f64);
    Shape {
        value: real(sample.sum),
        per_second: seconds.map(|seconds| real(rate / seconds)),
        min: some(sample.smallest),
        max: some(sample.largest),
        count: spread.as_ref().map(|spread| spread.count),
        average: spread
            .as_ref()
            .filter(|spread| spread.count > 0)
            .map(|spread| real(sample.sum / spread.count as f64)),
        quantiles: spread
            .as_ref()
            .filter(|spread| spread.size() > 0)
            .map(|spread| {
                shares
                    .iter()
                    .filter_map(|share| Some((share_name(*share), real(spread.quantile(*share)?))))
                    .collect()
            }),
    }
}
