//! Talks to one serial device at a time, after the owner approved exactly this port and these
//! frames. Opening a port already does something: it can reset the device.

pub mod frame;
pub mod journal;
pub mod port;
#[cfg(unix)]
pub mod unix;

use std::time::{Duration, Instant};

use lattice_pack_sdk::{
    input, EffectRequest, ErrorCode, Grant, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::frame::{frames, hex, readable, Frame, FrameInput, MAX_SENT};
use crate::journal::{begin, finish, newest, Entry};
use crate::port::{check_name, Line, Ports, Settings, SystemPorts};

const OPEN: &str = "device.open";
const LOOK: Duration = Duration::from_millis(20);
/// Most bytes that one run takes from a device.
const MAX_HEARD: usize = 1024 * 1024;

/// The pack. `P` is how ports are opened, which tests replace.
#[derive(Debug, Default)]
pub struct HwSerial<P: Ports = SystemPorts> {
    ports: P,
}

#[derive(Deserialize)]
struct SendInput {
    port: String,
    #[serde(flatten)]
    settings: Settings,
    frames: Vec<FrameInput>,
    #[serde(default)]
    settle_ms: u64,
    #[serde(default = "usual_gap")]
    gap_ms: u64,
}

fn usual_gap() -> u64 {
    50
}

#[derive(Deserialize)]
struct ListenInput {
    port: String,
    #[serde(flatten)]
    settings: Settings,
    #[serde(default = "usual_time")]
    seconds: u64,
    #[serde(default = "usual_bytes")]
    max_bytes: usize,
}

fn usual_time() -> u64 {
    10
}

fn usual_bytes() -> usize {
    64 * 1024
}

#[derive(Deserialize)]
struct LogInput {
    #[serde(default)]
    before: Option<u64>,
    #[serde(default = "usual_entries")]
    limit: u32,
}

fn usual_entries() -> u32 {
    50
}

#[derive(Debug, Default, Serialize)]
struct Heard {
    bytes: usize,
    hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

impl Heard {
    fn of(bytes: &[u8]) -> Self {
        Self {
            bytes: bytes.len(),
            hex: hex(bytes),
            text: readable(bytes),
        }
    }
}

#[derive(Serialize)]
struct Exchange {
    sent: Entry,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply: Option<Heard>,
    /// Whether the answer ended as asked. Without a rule for its end it is null.
    complete: Option<bool>,
}

#[derive(Serialize)]
struct Sent {
    port: String,
    exchanges: Vec<Exchange>,
}

#[derive(Serialize)]
struct Listened {
    port: String,
    heard: Heard,
    /// More came than was asked for, and the rest was not read.
    full: bool,
}

#[derive(Serialize)]
struct Log {
    entries: Vec<Entry>,
}

/// The clock of one run.
struct Clock {
    began_ms: u64,
    began: Instant,
}

impl Clock {
    fn now_ms(&self) -> u64 {
        self.began_ms
            .saturating_add(u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX))
    }
}

fn stop_if_cancelled(host: &dyn Host) -> PackResult<()> {
    if host.cancelled() {
        Err(PackError::new(ErrorCode::Cancelled, "stopped"))
    } else {
        Ok(())
    }
}

/// Waits without missing that the run was cancelled.
fn pause(host: &dyn Host, time: Duration) -> PackResult<()> {
    let until = Instant::now() + time;
    loop {
        stop_if_cancelled(host)?;
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(LOOK));
    }
}

/// Asks the owner to open a port, with everything that will be sent through it.
fn ask(
    host: &dyn Host,
    request: &Request,
    clock: &Clock,
    port: &str,
    settings: &Settings,
    frames: &[Frame],
) -> PackResult<Grant> {
    let bytes: usize = frames.iter().map(|frame| frame.bytes.len()).sum();
    let summary = match (request.locale.starts_with("ko"), frames.len()) {
        (true, 0) => format!(
            "{port} 포트를 {} baud로 열고 듣기만 합니다. 여는 것만으로 장치가 다시 시작될 수 있습니다.",
            settings.baud
        ),
        (true, count) => format!(
            "{port} 포트를 {} baud로 열고 프레임 {count}개({bytes}바이트)를 보냅니다. 여는 것만으로 장치가 다시 시작될 수 있습니다.",
            settings.baud
        ),
        (false, 0) => format!(
            "Open {port} at {} baud and only listen. Opening alone can restart the device.",
            settings.baud
        ),
        (false, count) => format!(
            "Open {port} at {} baud and send {count} frames ({bytes} bytes). Opening alone can restart the device.",
            settings.baud
        ),
    };
    let shown: Vec<Value> = frames
        .iter()
        .map(|frame| json!({"hex": hex(&frame.bytes), "text": readable(&frame.bytes)}))
        .collect();
    let effect = EffectRequest {
        kind: OPEN.into(),
        summary,
        payload: json!({
            "device": "serial",
            "port": port,
            "settings": settings,
            "frames": shown,
        }),
    };
    let grant = host.authorize(&effect)?;
    if grant.id.is_empty() || grant.expires_at_ms <= clock.now_ms() {
        return Err(PackError::denied("the approval is no longer valid"));
    }
    Ok(grant)
}

/// Reads until the answer is complete, the time is over or the limit is reached.
fn listen(
    host: &dyn Host,
    line: &mut dyn Line,
    time: Duration,
    most: usize,
    done: impl Fn(&[u8]) -> bool,
    mut each: impl FnMut(&[u8]) -> PackResult<()>,
) -> PackResult<Vec<u8>> {
    let until = Instant::now() + time;
    let mut heard = Vec::new();
    let mut part = [0_u8; 1_024];
    loop {
        stop_if_cancelled(host)?;
        let left = until.saturating_duration_since(Instant::now());
        let room = (most - heard.len()).min(part.len());
        if left.is_zero() || room == 0 || done(&heard) {
            return Ok(heard);
        }
        let count = line.read(&mut part[..room], left.min(LOOK))?;
        if count > 0 {
            heard.extend_from_slice(&part[..count]);
            each(&part[..count])?;
        }
    }
}

impl<P: Ports> HwSerial<P> {
    fn send(&self, host: &dyn Host, request: &Request, clock: &Clock) -> PackResult<Outcome> {
        let input: SendInput = input(request)?;
        check_name(&input.port)?;
        let frames = frames(&input.frames)?;
        let grant = ask(host, request, clock, &input.port, &input.settings, &frames)?;
        let mut line = self.ports.open(&input.port, &input.settings)?;
        pause(host, Duration::from_millis(input.settle_ms))?;
        let speed = f64::from(input.settings.bytes_per_second());
        let mut exchanges = Vec::with_capacity(frames.len());
        let mut free = Instant::now();
        for (number, frame) in frames.iter().enumerate() {
            pause(host, free.saturating_duration_since(Instant::now()))?;
            let mut entry = begin(
                host,
                clock.now_ms(),
                &input.port,
                &grant.id,
                hex(&frame.bytes),
            )?;
            let needed = Duration::from_secs_f64(frame.bytes.len() as f64 / speed);
            let started = Instant::now();
            if let Err(error) = line.write(&frame.bytes, needed * 2 + Duration::from_secs(5)) {
                finish(host, &mut entry, "failed")?;
                return Err(error);
            }
            finish(host, &mut entry, "sent")?;
            // WHY: the system takes bytes faster than the line carries them, so the pace is kept here.
            free = started + needed + Duration::from_millis(input.gap_ms);
            let ruled = !frame.ends.is_empty() || frame.count.is_some();
            let done = |heard: &[u8]| {
                (!frame.ends.is_empty() && heard.ends_with(&frame.ends))
                    || frame.count.is_some_and(|count| heard.len() >= count)
            };
            let (reply, complete) = if frame.reply_ms == 0 {
                (None, None)
            } else {
                let time = Duration::from_millis(frame.reply_ms) + needed;
                let most = frame.count.unwrap_or(MAX_SENT);
                let heard = listen(host, line.as_mut(), time, most, done, |_| Ok(()))?;
                (Some(Heard::of(&heard)), ruled.then(|| done(&heard)))
            };
            exchanges.push(Exchange {
                sent: entry,
                reply,
                complete,
            });
            host.progress(((number + 1) * 1_000 / frames.len()) as u32, "send");
        }
        pause(host, free.saturating_duration_since(Instant::now()))?;
        Outcome::of(&Sent {
            port: input.port,
            exchanges,
        })
    }

    fn listen(&self, host: &dyn Host, request: &Request, clock: &Clock) -> PackResult<Outcome> {
        let input: ListenInput = input(request)?;
        check_name(&input.port)?;
        ask(host, request, clock, &input.port, &input.settings, &[])?;
        let mut line = self.ports.open(&input.port, &input.settings)?;
        let most = input.max_bytes.min(MAX_HEARD);
        let time = Duration::from_secs(input.seconds);
        let heard = listen(
            host,
            line.as_mut(),
            time,
            most,
            |_| false,
            |part| host.emit("heard", &json!({"hex": hex(part), "text": readable(part)})),
        )?;
        Outcome::of(&Listened {
            port: input.port,
            full: heard.len() >= most,
            heard: Heard::of(&heard),
        })
    }
}

impl<P: Ports> Pack for HwSerial<P> {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let clock = Clock {
            began_ms: request.now_ms,
            began: Instant::now(),
        };
        match request.action.as_str() {
            "send" => self.send(host, request, &clock),
            "listen" => self.listen(host, request, &clock),
            "log" => {
                let input: LogInput = input(request)?;
                Outcome::of(&Log {
                    entries: newest(host, input.before, input.limit)?,
                })
            }
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
