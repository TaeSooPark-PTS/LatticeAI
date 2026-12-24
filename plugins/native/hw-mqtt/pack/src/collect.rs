//! Reads values and commands from the allowed topics.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::{Duration, Instant};

use base64::Engine;
use lattice_pack_sdk::{Host, Outcome, PackError, PackResult};
use serde::Serialize;
use serde_json::{json, Value};

use crate::ledger::first_time;
use crate::link::Link;
use crate::packet::Message;
use crate::policy::{covers, Policy};

/// Most bytes in the file of values.
const MAX_FILE: usize = 32 * 1024 * 1024;
/// Most commands in one result.
const MAX_COMMANDS: usize = 1_000;
/// Most topics in one result.
const MAX_TOPICS: usize = 1_000;
/// Longest value or command that the result itself shows.
const MAX_SHOWN: usize = 4_096;

/// What happened with a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// New and complete. It appears here once and never again.
    Accepted,
    /// Was stored in the broker, so nobody knows how old it is.
    Retained,
    /// Its `id` was accepted before.
    Duplicate,
    /// Has no `id`, so a repetition could not be noticed.
    NoId,
    /// Is longer than a command may be.
    TooLong,
}

#[derive(Debug, Serialize)]
struct Command {
    topic: String,
    verdict: Verdict,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    /// Only accepted commands have it.
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<Value>,
    at_ms: u64,
}

#[derive(Debug, Default, Serialize)]
struct Topic {
    topic: String,
    messages: u64,
    retained: u64,
    first_ms: u64,
    last_ms: u64,
    last: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    numbers: Option<Numbers>,
}

#[derive(Debug, Clone, Copy, Serialize)]
struct Numbers {
    count: u64,
    least: f64,
    most: f64,
    mean: f64,
}

/// Why reading ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Time,
    Messages,
    Size,
    Cancelled,
    /// Something broke, such as the connection. Everything before it is in the result.
    Failed,
}

#[derive(Debug, Serialize)]
struct Collected {
    ended: End,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
    values: u64,
    /// Messages on topics that nobody asked for. They were thrown away.
    uninvited: u64,
    topics: Vec<Topic>,
    commands: Vec<Command>,
}

/// How much is read.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub time: Duration,
    pub messages: u64,
}

struct Collector<'a> {
    host: &'a dyn Host,
    policy: &'a Policy,
    began_ms: u64,
    began: Instant,
    file: Vec<u8>,
    topics: BTreeMap<String, Topic>,
    commands: Vec<Command>,
    values: u64,
    uninvited: u64,
}

fn internal(error: impl std::fmt::Display) -> PackError {
    PackError::internal(error.to_string())
}

fn shown(payload: &[u8]) -> String {
    let text = String::from_utf8_lossy(payload);
    text.chars().take(MAX_SHOWN / 4).collect()
}

/// The identity of a command: the field `id`, a text or a whole number.
fn identity(command: &Value) -> Option<String> {
    match command.get("id")? {
        Value::String(id) if !id.is_empty() && id.len() <= 200 => Some(id.clone()),
        Value::Number(id) if id.is_i64() || id.is_u64() => Some(id.to_string()),
        _ => None,
    }
}

impl Collector<'_> {
    fn now_ms(&self) -> u64 {
        let passed = u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.began_ms.saturating_add(passed)
    }

    fn take(&mut self, message: &Message) -> PackResult<()> {
        if self.policy.commands.contains(&message.topic) {
            self.command(message)
        } else if self
            .policy
            .read
            .iter()
            .any(|filter| covers(filter, &message.topic))
        {
            self.value(message)
        } else {
            self.uninvited += 1;
            Ok(())
        }
    }

    fn command(&mut self, message: &Message) -> PackResult<()> {
        let parsed: Option<Value> = serde_json::from_slice(&message.payload).ok();
        let id = parsed.as_ref().and_then(identity);
        let verdict = if message.retained {
            Verdict::Retained
        } else if message.payload.len() > MAX_SHOWN {
            Verdict::TooLong
        } else {
            match &id {
                None => Verdict::NoId,
                Some(id) => {
                    if first_time(self.host, &self.policy.address, &message.topic, id)? {
                        Verdict::Accepted
                    } else {
                        Verdict::Duplicate
                    }
                }
            }
        };
        self.commands.push(Command {
            topic: message.topic.clone(),
            verdict,
            id,
            command: parsed.filter(|_| verdict == Verdict::Accepted),
            at_ms: self.now_ms(),
        });
        Ok(())
    }

    fn value(&mut self, message: &Message) -> PackResult<()> {
        let at_ms = self.now_ms();
        let mut line =
            json!({"at_ms": at_ms, "topic": message.topic, "retained": message.retained});
        match std::str::from_utf8(&message.payload) {
            Ok(text) => line["text"] = json!(text),
            Err(_) => {
                let bytes = base64::engine::general_purpose::STANDARD.encode(&message.payload);
                line["base64"] = json!(bytes);
            }
        }
        writeln!(self.file, "{line}").map_err(internal)?;
        self.values += 1;
        let topic = self
            .topics
            .entry(message.topic.clone())
            .or_insert_with(|| Topic {
                topic: message.topic.clone(),
                first_ms: at_ms,
                ..Topic::default()
            });
        topic.messages += 1;
        topic.retained += u64::from(message.retained);
        topic.last_ms = at_ms;
        topic.last = shown(&message.payload);
        let number = std::str::from_utf8(&message.payload)
            .ok()
            .and_then(|text| text.trim().parse::<f64>().ok())
            .filter(|number| number.is_finite());
        if let (Some(number), false) = (number, message.retained) {
            let numbers = topic.numbers.get_or_insert(Numbers {
                count: 0,
                least: number,
                most: number,
                mean: 0.0,
            });
            numbers.count += 1;
            numbers.least = numbers.least.min(number);
            numbers.most = numbers.most.max(number);
            numbers.mean += (number - numbers.mean) / numbers.count as f64;
        }
        self.host.emit("value", &line)
    }

    fn full(&self, limits: Limits) -> Option<End> {
        let messages = self.values + self.commands.len() as u64;
        if messages >= limits.messages || self.commands.len() >= MAX_COMMANDS {
            Some(End::Messages)
        } else if self.file.len() >= MAX_FILE || self.topics.len() >= MAX_TOPICS {
            Some(End::Size)
        } else {
            None
        }
    }
}

/// Reads until a limit is reached. A connection that breaks later does not lose what came before.
pub fn collect(
    host: &dyn Host,
    policy: &Policy,
    client: &str,
    now_ms: u64,
    limits: Limits,
) -> PackResult<Outcome> {
    let topics = [policy.read.as_slice(), &policy.commands].concat();
    if topics.is_empty() {
        return Err(
            PackError::denied("no topic to read is allowed with this broker").at("/broker"),
        );
    }
    let mut link = Link::open(host, policy, client)?;
    link.subscribe(&topics)?;
    let mut collector = Collector {
        host,
        policy,
        began_ms: now_ms,
        began: Instant::now(),
        file: Vec::new(),
        topics: BTreeMap::new(),
        commands: Vec::new(),
        values: 0,
        uninvited: 0,
    };
    let mut problem = None;
    let ended = loop {
        if host.cancelled() {
            break End::Cancelled;
        }
        if let Some(end) = collector.full(limits) {
            break end;
        }
        let left = limits.time.saturating_sub(collector.began.elapsed());
        if left.is_zero() {
            break End::Time;
        }
        let step = link.message(left).and_then(|message| match message {
            Some(message) => {
                collector.take(&message)?;
                link.handled(&message)
            }
            None => Ok(()),
        });
        if let Err(error) = step {
            problem = Some(error.message);
            break End::Failed;
        }
    };
    let outcome = Outcome::of(&Collected {
        ended,
        problem,
        values: collector.values,
        uninvited: collector.uninvited,
        topics: collector.topics.into_values().collect(),
        commands: collector.commands,
    })?;
    if collector.file.is_empty() {
        return Ok(outcome);
    }
    Ok(outcome.with_file("values.jsonl", "application/x-ndjson", collector.file))
}
