//! Sends a command to a machine only when a person confirmed it twice and an emergency stop that
//! works without this computer is known to be there.
//!
//! The stop has its own port and its own relay. Commands stay off until a test has shown that it
//! opens its contact and takes the machine down, and they go off again after twelve hours. No
//! setting turns them on without the test.

pub mod proof;
pub mod relay;
pub mod setup;

use std::time::{Duration, Instant};

use hw_serial_pack::frame::{from_hex, hex};
use hw_serial_pack::journal::{begin, finish, newest, Entry};
use hw_serial_pack::port::{Line, Ports, SystemPorts};
use lattice_pack_sdk::{
    input, EffectRequest, ErrorCode, Grant, Host, Outcome, Pack, PackError, PackResult, Request,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::proof::{Failure, Look, Proof, Step};
use crate::relay::{question, released, ANSWER};
use crate::setup::{all, find, forget, keep, prepare, take, Kept, Pending, Setup, WAIT_MS};

const OPEN: &str = "device.open";
const TURN: Duration = Duration::from_millis(20);
/// How long a device may take to answer.
const PATIENCE: Duration = Duration::from_millis(250);
const BETWEEN: Duration = Duration::from_millis(100);
/// Looks without an answer of the relay that count as a pressed stop.
const SILENT: u32 = 2;

/// The pack. `P` is how ports are opened, which tests replace.
#[derive(Debug, Default)]
pub struct HomelabInterlock<P: Ports = SystemPorts> {
    ports: P,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Testing {
    name: String,
    port: String,
    device: String,
    #[serde(default = "usual_minutes")]
    seconds: u64,
}

fn usual_minutes() -> u64 {
    120
}

#[derive(Deserialize)]
struct Preparing {
    name: String,
    command: String,
}

#[derive(Deserialize)]
struct Confirming {
    name: String,
    port: String,
    device: String,
    code: String,
}

#[derive(Deserialize)]
struct Stopping {
    name: String,
    port: String,
}

#[derive(Deserialize)]
struct Reading {
    #[serde(default)]
    before: Option<u64>,
    #[serde(default = "usual_entries")]
    limit: u32,
}

fn usual_entries() -> u32 {
    50
}

#[derive(Serialize)]
struct Machine {
    name: String,
    port: String,
    device: String,
    commands: Vec<String>,
    /// Commands are allowed until then. Null means that they are off.
    until_ms: Option<u64>,
}

#[derive(Serialize)]
struct Machines {
    machines: Vec<Machine>,
}

#[derive(Serialize)]
struct Tested {
    proven: bool,
    presses: u32,
    problem: Option<&'static str>,
    until_ms: Option<u64>,
}

#[derive(Serialize)]
struct Prepared {
    command: String,
    hex: String,
    code: String,
    until_ms: u64,
}

#[derive(Serialize)]
struct Done {
    sent: Entry,
    /// Why the machine was stopped again, if it was.
    stopped: Option<&'static str>,
}

#[derive(Serialize)]
struct Log {
    entries: Vec<Entry>,
}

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

/// Sends a frame and takes what comes back until it is long enough or the device is silent.
fn exchange(line: &mut dyn Line, frame: &[u8], most: usize) -> PackResult<Vec<u8>> {
    let mut part = [0; 256];
    // WHY: an answer that came too late must not be taken for the answer to this question.
    while line.read(&mut part, Duration::ZERO)? > 0 {}
    line.write(frame, PATIENCE)?;
    let until = Instant::now() + PATIENCE;
    let mut heard = Vec::new();
    while heard.len() < most {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let room = (most - heard.len()).min(part.len());
        let count = line.read(&mut part[..room], left.min(TURN))?;
        heard.extend_from_slice(&part[..count]);
    }
    Ok(heard)
}

/// Whether the emergency stop is released. A relay that is gone gives none.
fn look_at_relay(line: &mut dyn Line, setup: &Setup) -> Option<bool> {
    let answer = exchange(line, &question(&setup.relay), ANSWER).ok()?;
    released(&setup.relay, &answer)
}

fn runs(line: &mut dyn Line, setup: &Setup) -> PackResult<bool> {
    let sign = from_hex(&setup.status.running)?;
    let question = from_hex(&setup.status.hex)?;
    Ok(exchange(line, &question, sign.len()).is_ok_and(|heard| heard == sign))
}

fn machine(kept: &Kept, now_ms: u64) -> Machine {
    Machine {
        name: kept.setup.name.clone(),
        port: kept.setup.port.clone(),
        device: kept.setup.device.clone(),
        commands: kept
            .setup
            .commands
            .iter()
            .map(|command| command.name.clone())
            .collect(),
        until_ms: kept.until_ms(now_ms),
    }
}

fn machines(host: &dyn Host, now_ms: u64) -> PackResult<Outcome> {
    Outcome::of(&Machines {
        machines: all(host)?
            .iter()
            .map(|kept| machine(kept, now_ms))
            .collect(),
    })
}

/// The ports are part of the input because they are all that the application lets this run open.
fn same_ports(setup: &Setup, port: &str, device: Option<&str>) -> PackResult<()> {
    let differs = |place: &str| {
        Err(PackError::invalid("is not the port that this machine was set up with").at(place))
    };
    if setup.port != port {
        return differs("/port");
    }
    if device.is_some_and(|device| device != setup.device) {
        return differs("/device");
    }
    Ok(())
}

fn ask(
    host: &dyn Host,
    clock: &Clock,
    setup: &Setup,
    summary: String,
    frames: &[&str],
) -> PackResult<Grant> {
    let shown: Vec<Value> = frames.iter().map(|frame| json!({"hex": frame})).collect();
    let grant = host.authorize(&EffectRequest {
        kind: OPEN.into(),
        summary,
        payload: json!({
            "device": "serial",
            "port": setup.port,
            "relay_port": setup.device,
            "frames": shown,
        }),
    })?;
    if grant.id.is_empty() || grant.expires_at_ms <= clock.now_ms() {
        return Err(PackError::denied("the approval is no longer valid"));
    }
    Ok(grant)
}

/// Sends one frame that is in the log before it leaves.
fn send(
    host: &dyn Host,
    clock: &Clock,
    line: &mut dyn Line,
    setup: &Setup,
    grant: &Grant,
    frame: &str,
) -> PackResult<Entry> {
    let bytes = from_hex(frame)?;
    let mut entry = begin(host, clock.now_ms(), &setup.port, &grant.id, hex(&bytes))?;
    let written = line.write(&bytes, Duration::from_secs(5));
    let state = if written.is_ok() { "sent" } else { "failed" };
    // WHY: closing the port early could lose the end of the frame, which may be the stop command.
    let speed = f64::from(setup.line.bytes_per_second());
    std::thread::sleep(Duration::from_secs_f64(bytes.len() as f64 / speed) + BETWEEN);
    finish(host, &mut entry, state)?;
    written.map(|()| entry)
}

/// Watches the stop after a command. Gives the reason for stopping the machine, if there is one.
fn watch(
    host: &dyn Host,
    relay: &mut dyn Line,
    setup: &Setup,
    time: Duration,
) -> Option<&'static str> {
    let until = Instant::now() + time;
    let mut silent = 0;
    while Instant::now() < until {
        match look_at_relay(relay, setup) {
            Some(true) => silent = 0,
            Some(false) => return Some("pressed"),
            None => silent += 1,
        }
        if silent >= SILENT {
            return Some("no_relay");
        }
        if host.cancelled() {
            return Some("cancelled");
        }
        std::thread::sleep(BETWEEN);
    }
    None
}

impl<P: Ports> HomelabInterlock<P> {
    fn test(&self, host: &dyn Host, request: &Request, clock: &Clock) -> PackResult<Outcome> {
        let input: Testing = input(request)?;
        let mut kept = find(host, &input.name)?;
        same_ports(&kept.setup, &input.port, Some(&input.device))?;
        let ko = request.locale.starts_with("ko");
        let summary = if ko {
            format!("{}의 비상정지를 시험합니다. 두 포트를 열고 상태만 묻습니다. 여는 것만으로 장치가 다시 시작될 수 있습니다.", input.name)
        } else {
            format!("Test the emergency stop of {}. Opens two ports and only asks for the state. Opening alone can restart a device.", input.name)
        };
        ask(host, clock, &kept.setup, summary, &[&kept.setup.status.hex])?;
        kept.proven_at_ms = None;
        keep(host, &kept)?;
        let setup = kept.setup.clone();
        let mut relay = self.ports.open(&setup.device, &setup.relay_line)?;
        let mut line = self.ports.open(&setup.port, &setup.line)?;
        let wanted = 2 + (request.seed % 2) as u32;
        let mut proof = Proof::new(wanted);
        let mut before = None;
        let until = Instant::now() + Duration::from_secs(input.seconds);
        let problem = loop {
            if host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            if Instant::now() >= until {
                break Some("time_is_over");
            }
            let look = Look {
                released: look_at_relay(relay.as_mut(), &setup),
                running: runs(line.as_mut(), &setup)?,
                at_ms: clock.now_ms(),
            };
            let step = proof.look(look);
            if before != Some((step, proof.pressed())) {
                before = Some((step, proof.pressed()));
                let word = match step {
                    Step::Ready => "ready",
                    Step::Press => "press",
                    Step::Release => "release",
                    Step::Wait => "wait",
                    Step::Proven | Step::Failed(_) => "end",
                };
                let left = wanted - proof.pressed();
                host.emit("step", &json!({"do": word, "presses_left": left}))?;
            }
            match step {
                Step::Proven => break None,
                Step::Failed(Failure::NoRelay) => break Some("no_relay"),
                Step::Failed(Failure::StillRunning) => break Some("still_running"),
                Step::Failed(Failure::TooOften) => break Some("too_often"),
                _ => std::thread::sleep(BETWEEN),
            }
        };
        if problem.is_none() {
            kept.proven_at_ms = Some(clock.now_ms());
            keep(host, &kept)?;
        }
        Outcome::of(&Tested {
            proven: problem.is_none(),
            presses: proof.pressed(),
            problem,
            until_ms: kept.until_ms(clock.now_ms()),
        })
    }

    fn confirm(&self, host: &dyn Host, request: &Request, clock: &Clock) -> PackResult<Outcome> {
        let input: Confirming = input(request)?;
        let kept = find(host, &input.name)?;
        let setup = &kept.setup;
        same_ports(setup, &input.port, Some(&input.device))?;
        kept.check(clock.now_ms())?;
        let pending = take(host, &input.name)?.ok_or_else(|| {
            PackError::new(ErrorCode::NotFound, "no command waits; prepare it first").at("/code")
        })?;
        if pending.code != input.code.trim() {
            return Err(
                PackError::denied("the code is wrong; prepare the command again").at("/code"),
            );
        }
        let late = || {
            Err(PackError::new(
                ErrorCode::TimedOut,
                "the command waited too long; prepare it again",
            ))
        };
        if clock.now_ms() >= pending.until_ms {
            return late();
        }
        let command = setup.command(&pending.command)?;
        let summary = if request.locale.starts_with("ko") {
            format!(
                "실제 장치 {}에 명령 “{}”을 보냅니다. 비상정지가 눌리면 정지 명령을 보냅니다.",
                setup.name, command.name
            )
        } else {
            format!("Send “{}” to the real machine {}. If the emergency stop is pressed, the stop command follows.", command.name, setup.name)
        };
        let frames = [&*setup.status.hex, &*command.hex, &*setup.stop];
        let grant = ask(host, clock, setup, summary, &frames)?;
        // WHY: the approval may have taken long, and both limits count at the moment of sending.
        if clock.now_ms() >= pending.until_ms {
            return late();
        }
        kept.check(clock.now_ms())?;
        let mut relay = self.ports.open(&setup.device, &setup.relay_line)?;
        let mut line = self.ports.open(&setup.port, &setup.line)?;
        if !runs(line.as_mut(), setup)? {
            return Err(PackError::new(
                ErrorCode::Unavailable,
                "the machine does not answer as a running machine",
            ));
        }
        match look_at_relay(relay.as_mut(), setup) {
            Some(true) => {}
            Some(false) => return Err(PackError::denied("the emergency stop is pressed")),
            None => return Err(PackError::denied("the emergency stop does not answer")),
        }
        let sent = send(host, clock, line.as_mut(), setup, &grant, &command.hex);
        let time = Duration::from_secs(command.watch_seconds);
        let stopped = match &sent {
            Ok(_) => watch(host, relay.as_mut(), setup, time),
            Err(_) => Some("failed"),
        };
        if stopped.is_some() {
            send(host, clock, line.as_mut(), setup, &grant, &setup.stop)?;
        }
        Outcome::of(&Done {
            sent: sent?,
            stopped,
        })
    }

    fn stop(&self, host: &dyn Host, request: &Request, clock: &Clock) -> PackResult<Outcome> {
        let input: Stopping = input(request)?;
        let kept = find(host, &input.name)?;
        let setup = &kept.setup;
        same_ports(setup, &input.port, None)?;
        let summary = if request.locale.starts_with("ko") {
            format!("실제 장치 {}에 정지 명령을 보냅니다.", setup.name)
        } else {
            format!("Send the stop command to the real machine {}.", setup.name)
        };
        let grant = ask(host, clock, setup, summary, &[&setup.stop])?;
        take(host, &input.name)?;
        let mut line = self.ports.open(&setup.port, &setup.line)?;
        Outcome::of(&Done {
            sent: send(host, clock, line.as_mut(), setup, &grant, &setup.stop)?,
            stopped: Some("asked"),
        })
    }
}

fn begin_command(host: &dyn Host, request: &Request, now_ms: u64) -> PackResult<Outcome> {
    let input: Preparing = input(request)?;
    let kept = find(host, &input.name)?;
    kept.check(now_ms)?;
    let command = kept.setup.command(&input.command)?;
    let pending = Pending {
        command: command.name.clone(),
        code: format!("{:06}", request.seed % 1_000_000),
        until_ms: now_ms + WAIT_MS,
    };
    prepare(host, &input.name, &pending)?;
    Outcome::of(&Prepared {
        hex: hex(&from_hex(&command.hex)?),
        command: pending.command,
        code: pending.code,
        until_ms: pending.until_ms,
    })
}

impl<P: Ports> Pack for HomelabInterlock<P> {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let clock = Clock {
            began_ms: request.now_ms,
            began: Instant::now(),
        };
        match request.action.as_str() {
            "setup" => {
                let setup: Setup = input(request)?;
                setup.check()?;
                let kept = Kept {
                    setup,
                    proven_at_ms: None,
                };
                keep(host, &kept)?;
                machines(host, request.now_ms)
            }
            "remove" => {
                let input: Named = input(request)?;
                find(host, &input.name)?;
                forget(host, &input.name)?;
                machines(host, request.now_ms)
            }
            "status" => machines(host, request.now_ms),
            "test" => self.test(host, request, &clock),
            "prepare" => begin_command(host, request, request.now_ms),
            "confirm" => self.confirm(host, request, &clock),
            "stop" => self.stop(host, request, &clock),
            "log" => {
                let input: Reading = input(request)?;
                Outcome::of(&Log {
                    entries: newest(host, input.before, input.limit)?,
                })
            }
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
