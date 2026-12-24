//! Takes what programs on this computer send with their OpenTelemetry exporters.
//!
//! It listens only on the addresses that no other computer can reach, and sends nothing itself.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, Host, LogLevel, Outcome, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::binary::{self, Signal};
use crate::export::file_name;
use crate::http::{Connection, Failure, Refusal, Room, Share};
use crate::json;
use crate::mask::{Mask, Masked};
use crate::model::{Item, Origin};
use crate::out::{Lines, MOST};

const MOST_CONNECTIONS: usize = 32;
/// Bodies of all connections together.
const MEMORY: usize = 160 * 1024 * 1024;
/// How long the main loop waits for a message before it looks for new connections.
const TICK: Duration = Duration::from_millis(5);

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Input {
    /// 0 takes any free port.
    port: u16,
    seconds: u64,
    /// Ends after so long without a message, once there was one.
    idle_seconds: Option<u64>,
    most_mib: u64,
    name: String,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            port: 4318,
            seconds: 60,
            idle_seconds: None,
            most_mib: 256,
            name: "collected".into(),
        }
    }
}

#[derive(Serialize)]
struct Output {
    /// Where it listened.
    addresses: Vec<String>,
    ended: Ended,
    seconds: f64,
    messages: u64,
    refused: u64,
    spans: u64,
    logs: u64,
    metrics: u64,
    services: Vec<String>,
    bytes: u64,
    masked: Vec<Masked>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Ended {
    Time,
    Idle,
    Full,
}

/// A body on its way from a connection to the one place that writes.
struct Parcel {
    signal: Signal,
    json: bool,
    body: Vec<u8>,
    answer: SyncSender<Result<(), Refusal>>,
}

const DAMAGED: Refusal = Refusal {
    status: 400,
    why: "this is not complete OTLP",
};
const FULL: Refusal = Refusal {
    status: 503,
    why: "the collection has ended",
};

pub fn collect(host: &dyn Host, request: &Request, input: &Input) -> PackResult<Outcome> {
    if !request.blobs.is_empty() {
        return Err(PackError::invalid("collecting takes no files").at("/files"));
    }
    let listeners = listen(input.port)?;
    let addresses: Vec<String> = listeners
        .iter()
        .filter_map(|listener| listener.local_addr().ok())
        .map(|address| format!("http://{address}"))
        .collect();
    host.log(
        LogLevel::Info,
        &format!("listening on {}", addresses.join(" and ")),
    );
    let mut work = Work {
        mask: Mask::new()?,
        lines: Lines::new(input.most_mib.saturating_mul(1 << 20).min(MOST)),
        known: None,
        services: Vec::new(),
        output: Output {
            addresses,
            ended: Ended::Time,
            seconds: 0.0,
            messages: 0,
            refused: 0,
            spans: 0,
            logs: 0,
            metrics: 0,
            services: Vec::new(),
            bytes: 0,
            masked: Vec::new(),
        },
    };
    let over = AtomicBool::new(false);
    let open = AtomicUsize::new(0);
    let refused = AtomicUsize::new(0);
    let room = Room::new(MEMORY);
    let (sender, parcels) = sync_channel::<Parcel>(MOST_CONNECTIONS);
    let begin = Instant::now();
    let ended = std::thread::scope(|scope| {
        let _end = SetAtEnd(&over);
        // WHY: the receiver has to go before the threads are waited for, or they wait for answers.
        let parcels = parcels;
        let shared = Shared {
            over: &over,
            open: &open,
            refused: &refused,
            room: &room,
        };
        let mut accept = || {
            for listener in &listeners {
                while open.load(Ordering::Acquire) < MOST_CONNECTIONS {
                    let Ok((stream, from)) = listener.accept() else {
                        break;
                    };
                    if !from.ip().is_loopback() {
                        continue;
                    }
                    open.fetch_add(1, Ordering::AcqRel);
                    let sender = sender.clone();
                    scope.spawn(move || {
                        let _one = Less(shared.open);
                        if let Ok(connection) = Connection::new(stream, shared.over) {
                            serve(connection, shared, &sender);
                        }
                    });
                }
            }
        };
        work.run(host, input, begin, &parcels, &mut accept)
    });
    work.output.ended = ended?;
    work.output.seconds = (begin.elapsed().as_secs_f64() * 1e3).round() / 1e3;
    work.output.refused += refused.load(Ordering::Relaxed) as u64;
    work.output.services = work.services;
    work.output.services.sort_unstable();
    work.output.masked = work.mask.found();
    work.lines.end_line()?;
    work.output.bytes = work.lines.written;
    let mut outcome = Outcome::of(&work.output)?;
    if work.lines.items > 0 {
        outcome
            .files
            .push(work.lines.finish(&file_name(&input.name))?);
    }
    Ok(outcome)
}

/// Sets a flag when the scope is left, also by an error.
struct SetAtEnd<'a>(&'a AtomicBool);

impl Drop for SetAtEnd<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

struct Less<'a>(&'a AtomicUsize);

impl Drop for Less<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy)]
struct Shared<'s> {
    over: &'s AtomicBool,
    open: &'s AtomicUsize,
    refused: &'s AtomicUsize,
    room: &'s Room,
}

fn listen(port: u16) -> PackResult<Vec<TcpListener>> {
    let bind = |address: SocketAddr| {
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        Ok(listener)
    };
    let first = bind((Ipv4Addr::LOCALHOST, port).into()).map_err(|error: io::Error| {
        let why = match error.kind() {
            io::ErrorKind::AddrInUse => {
                format!("port {port} is in use, perhaps by another collector; choose another one")
            }
            _ => format!("cannot listen on port {port}: {error}"),
        };
        PackError::new(ErrorCode::Unavailable, why).at("/port")
    })?;
    let port = first.local_addr().map_or(port, |address| address.port());
    let second = bind((Ipv6Addr::LOCALHOST, port).into());
    // WHY: many computers have no IPv6, and then nobody sends that way.
    Ok(std::iter::once(first).chain(second.ok()).collect())
}

fn serve(mut connection: Connection<'_>, shared: Shared<'_>, sender: &SyncSender<Parcel>) {
    loop {
        let mut share = Share::new(shared.room);
        let mut json = false;
        let mut close = true;
        let result = connection.next(&mut share).and_then(|message| {
            json = message.json;
            close = message.close;
            let signal = signal(&message.method, &message.path).map_err(Failure::Refused)?;
            let (answer, answered) = sync_channel(1);
            let parcel = Parcel {
                signal,
                json,
                body: message.body,
                answer,
            };
            // WHY: both fail only when nobody takes parcels any more.
            sender.send(parcel).map_err(|_| Failure::Refused(FULL))?;
            let answer = answered.recv().unwrap_or(Err(FULL));
            answer.map_err(Failure::Refused)
        });
        drop(share);
        match result {
            Err(Failure::Gone) => return,
            Ok(()) => {
                let body: &[u8] = if json { b"{}" } else { b"" };
                if connection.answer(200, json, body, close).is_err() {
                    return;
                }
                if close {
                    return connection.close();
                }
            }
            Err(Failure::Refused(refusal)) => {
                shared.refused.fetch_add(1, Ordering::Relaxed);
                let body = status(refusal, json);
                if connection.answer(refusal.status, json, &body, true).is_ok() {
                    connection.close();
                }
                return;
            }
        }
    }
}

fn signal(method: &str, path: &str) -> Result<Signal, Refusal> {
    let signal = match path.split('?').next().unwrap_or_default() {
        "/v1/traces" => Signal::Traces,
        "/v1/logs" => Signal::Logs,
        "/v1/metrics" => Signal::Metrics,
        _ => {
            return Err(Refusal {
                status: 404,
                why: "send to /v1/traces, /v1/logs or /v1/metrics",
            })
        }
    };
    if method == "POST" {
        Ok(signal)
    } else {
        Err(Refusal {
            status: 405,
            why: "only POST is taken",
        })
    }
}

/// `google.rpc.Status` with the message in it, as OTLP wants its errors.
fn status(refusal: Refusal, json: bool) -> Vec<u8> {
    let text = refusal.why;
    if json {
        return json!({"message": text}).to_string().into_bytes();
    }
    let mut body = vec![0x12, text.len() as u8];
    body.extend_from_slice(text.as_bytes());
    body
}

/// The one place that reads, masks and writes.
struct Work {
    mask: Mask,
    lines: Lines,
    known: Option<(Origin, Origin)>,
    services: Vec<String>,
    output: Output,
}

impl Work {
    fn run(
        &mut self,
        host: &dyn Host,
        input: &Input,
        begin: Instant,
        parcels: &Receiver<Parcel>,
        accept: &mut dyn FnMut(),
    ) -> PackResult<Ended> {
        let length = Duration::from_secs(input.seconds);
        let mut last: Option<Instant> = None;
        let mut told = begin;
        loop {
            if host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "cancelled"));
            }
            accept();
            match parcels.recv_timeout(TICK) {
                Ok(parcel) => {
                    last = Some(Instant::now());
                    let result = self.take(&parcel);
                    let answer = match &result {
                        Ok(true) => Ok(()),
                        Ok(false) => Err(DAMAGED),
                        Err(_) => Err(FULL),
                    };
                    self.output.messages += u64::from(answer.is_ok());
                    // WHY: a program that went away needs no answer.
                    let _gone = parcel.answer.send(answer);
                    match result {
                        Err(error) if error.code == ErrorCode::LimitExceeded => {
                            return Ok(Ended::Full)
                        }
                        Err(error) => return Err(error),
                        Ok(_) => {}
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {}
            }
            let now = Instant::now();
            if now - told >= Duration::from_secs(1) {
                told = now;
                let done = (now - begin).as_secs_f64() / length.as_secs_f64();
                let text = format!(
                    "{} spans, {} logs, {} metrics",
                    self.output.spans, self.output.logs, self.output.metrics
                );
                host.progress(((done * 1_000.0) as u32).min(990), &text);
            }
            if now - begin >= length {
                return Ok(Ended::Time);
            }
            let quiet = input.idle_seconds.map(Duration::from_secs);
            if let (Some(quiet), Some(last)) = (quiet, last) {
                if now - last >= quiet {
                    return Ok(Ended::Idle);
                }
            }
        }
    }

    /// False when the body is damaged.
    fn take(&mut self, parcel: &Parcel) -> PackResult<bool> {
        let mut items = Vec::new();
        let mut each = |origin: &Origin, item: Item| {
            items.push((origin.clone(), item));
            Ok(())
        };
        // WHY: a message counts as a whole, so nothing is written before all of it is read.
        let whole = if parcel.json {
            match std::str::from_utf8(&parcel.body) {
                Ok(text) => json::read(text, &mut each)?.is_ok(),
                Err(_) => false,
            }
        } else {
            match binary::read(&parcel.body, parcel.signal, "message", &mut each) {
                Ok(()) => true,
                Err(error) if error.code == ErrorCode::InvalidInput => false,
                Err(error) => return Err(error),
            }
        };
        if !whole {
            return Ok(false);
        }
        for (origin, mut item) in items {
            self.mask.item(&mut item);
            if !matches!(&self.known, Some((raw, _)) if *raw == origin) {
                let mut clean = origin.clone();
                self.mask.origin(&mut clean);
                self.known = Some((origin, clean));
            }
            let Some((_, clean)) = &self.known else {
                continue;
            };
            let service = clean.service();
            if self.services.len() < 1_000 && !self.services.iter().any(|one| one == service) {
                self.services.push(service.to_string());
            }
            match &item {
                Item::Span(_) => self.output.spans += 1,
                Item::Log(_) => self.output.logs += 1,
                Item::Metric(_) => self.output.metrics += 1,
            }
            self.lines.add(clean, &item)?;
        }
        self.lines.end_line()?;
        Ok(true)
    }
}
