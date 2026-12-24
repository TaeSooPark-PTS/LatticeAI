//! Runs the program in the sandbox and tells whether, how and where it crashed.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use pack_confine::{run_with, Ending, Finished, Stop};
use pack_trace::{main_crash, read, Frame, Language, Role, Trace};

use crate::target::{confined, Target};

/// Programs that run at the same time.
pub const MOST_LANES: usize = 4;
const LOOK: Duration = Duration::from_millis(50);

/// One way in which the program fails. Two crashes with the same signature count as the same bug.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crash {
    pub kind: String,
    pub place: Option<String>,
    pub message: String,
    pub frames: Vec<Frame>,
}

impl Crash {
    pub fn signature(&self) -> String {
        match &self.place {
            Some(place) => format!("{} at {place}", self.kind),
            None => self.kind.clone(),
        }
    }

    fn from_trace(trace: &Trace, signal: Option<&str>) -> Self {
        let kind = if trace.kind.is_empty() {
            signal.unwrap_or("crash").to_owned()
        } else {
            trace.kind.clone()
        };
        Self {
            kind,
            place: trace.top().and_then(Frame::place),
            message: trace.message.clone(),
            frames: trace.frames.clone(),
        }
    }

    fn plain(kind: &str, message: &str) -> Self {
        Self {
            kind: kind.to_owned(),
            place: None,
            message: message.to_owned(),
            frames: Vec::new(),
        }
    }
}

/// What one run showed.
#[derive(Debug, Clone)]
pub struct Seen {
    pub crash: Option<Crash>,
    pub finished: Finished,
}

/// Names of the signals and Windows codes that end a broken program.
fn fault(ending: Ending) -> Option<&'static str> {
    let code = match ending {
        Ending::Signal(number) => {
            return Some(match number {
                4 => "SIGILL",
                5 => "SIGTRAP",
                6 => "SIGABRT",
                7 if cfg!(target_os = "linux") => "SIGBUS",
                10 if cfg!(target_os = "macos") => "SIGBUS",
                8 => "SIGFPE",
                9 => "SIGKILL",
                11 => "SIGSEGV",
                13 => "SIGPIPE",
                31 if cfg!(target_os = "linux") => "SIGSYS",
                _ => "ended by a signal",
            })
        }
        Ending::Exit(code) => code.cast_unsigned(),
    };
    match code {
        0xc000_0005 => Some("ACCESS_VIOLATION"),
        0xc000_001d => Some("ILLEGAL_INSTRUCTION"),
        0xc000_0094 => Some("INTEGER_DIVIDE_BY_ZERO"),
        0xc000_00fd => Some("STACK_OVERFLOW"),
        0xc000_0374 => Some("HEAP_CORRUPTION"),
        0xc000_0409 => Some("STACK_BUFFER_OVERRUN"),
        0x8000_0003 => Some("BREAKPOINT"),
        _ => None,
    }
}

fn stopped(stop: Stop) -> Crash {
    match stop {
        Stop::Cpu | Stop::Wall => Crash::plain("hang", "the program did not end in the given time"),
        Stop::Memory => Crash::plain("out of memory", "the program used more memory than it may"),
        Stop::Processes => {
            Crash::plain("too many processes", "the program started too many others")
        }
        Stop::Disk => Crash::plain("disk full", "the program wrote more files than it may"),
        Stop::Output => Crash::plain("endless output", "the program printed more than it may"),
        Stop::Cancelled => Crash::plain("cancelled", ""),
    }
}

pub struct Judge<'a> {
    pub target: &'a Target,
    host: &'a dyn Host,
}

impl<'a> Judge<'a> {
    pub fn new(target: &'a Target, host: &'a dyn Host) -> Self {
        Self { target, host }
    }

    pub fn lanes() -> usize {
        std::thread::available_parallelism().map_or(1, |cores| cores.get().min(MOST_LANES))
    }

    /// Runs the program once for every input and answers in the same order.
    pub fn see(&self, inputs: &[Vec<u8>]) -> PackResult<Vec<Seen>> {
        let next = AtomicUsize::new(0);
        let cancelled = AtomicBool::new(false);
        let mut seen: Vec<Option<Seen>> = vec![None; inputs.len()];
        let target = self.target;
        std::thread::scope(|scope| {
            let (sender, receiver) = mpsc::channel();
            for lane in 0..Self::lanes().min(inputs.len()) {
                let (sender, next, cancelled) = (sender.clone(), &next, &cancelled);
                scope.spawn(move || loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(input) = inputs.get(at) else { break };
                    let result = once(target, lane, input, cancelled);
                    if result.is_err() {
                        next.store(inputs.len(), Ordering::Relaxed);
                    }
                    if sender.send((at, result)).is_err() {
                        break;
                    }
                });
            }
            drop(sender);
            let mut failed = None;
            loop {
                match receiver.recv_timeout(LOOK) {
                    Ok((at, Ok(result))) => {
                        if let Some(place) = seen.get_mut(at) {
                            *place = Some(result);
                        }
                    }
                    Ok((_, Err(error))) => failed = failed.or(Some(error)),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if self.host.cancelled() {
                            cancelled.store(true, Ordering::Relaxed);
                            next.store(inputs.len(), Ordering::Relaxed);
                        }
                    }
                }
            }
            failed.map_or(Ok(()), Err)
        })?;
        if cancelled.load(Ordering::Relaxed) || self.host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped on request"));
        }
        let all: Vec<Seen> = seen.into_iter().flatten().collect();
        if all.len() == inputs.len() {
            Ok(all)
        } else {
            Err(PackError::internal("a run gave no answer"))
        }
    }
}

fn once(target: &Target, lane: usize, input: &[u8], cancelled: &AtomicBool) -> PackResult<Seen> {
    let stop = || cancelled.load(Ordering::Relaxed);
    let finished = run_with(&target.spec(lane, input)?, &stop).map_err(|error| confined(&error))?;
    let mut crash = judge(target, &finished);
    let unplaced = crash
        .as_ref()
        .is_some_and(|crash| crash.place.is_none() && finished.stop.is_none());
    if unplaced && fault(finished.ending).is_some() {
        if let Some(spec) = target.debugged(lane, input)? {
            let debugged = run_with(&spec, &stop).map_err(|error| confined(&error))?;
            let text = readable(target, &debugged.stdout);
            if let Some(trace) = read(&text)
                .iter()
                .find(|trace| trace.kind.starts_with("SIG") && !trace.frames.is_empty())
            {
                if let Some(crash) = &mut crash {
                    crash.place = trace
                        .frames
                        .iter()
                        .find(|frame| {
                            frame.own || (frame.module.is_none() && frame.function.is_some())
                        })
                        .and_then(Frame::place);
                    crash.frames.clone_from(&trace.frames);
                }
            }
        }
    }
    Ok(Seen { crash, finished })
}

/// Program output as text, with paths that start at the program instead of at our folder.
pub fn readable(target: &Target, bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let home = target.home();
    text.replace(&format!("file://{home}"), "")
        .replace(&home, "")
}

fn judge(target: &Target, finished: &Finished) -> Option<Crash> {
    if let Some(stop) = finished.stop {
        return Some(stopped(stop));
    }
    let fault = fault(finished.ending);
    let failed = !finished.succeeded();
    if !failed {
        return None;
    }
    let text = readable(target, &finished.stderr);
    let traces = read(&text);
    let told = main_crash(&traces)
        .filter(|trace| trace.role == Role::Crash)
        .filter(|trace| {
            fault.is_some() || trace.language != Language::Native || !trace.frames.is_empty()
        })
        .map(|trace| Crash::from_trace(trace, fault));
    if told.is_some() {
        return told;
    }
    if let Some(name) = fault {
        return Some(Crash::plain(name, ""));
    }
    match finished.ending {
        Ending::Exit(code) if target.setup.failing_exit => Some(Crash::plain(
            &format!("exit code {code}"),
            text.lines()
                .rfind(|line| !line.trim().is_empty())
                .unwrap_or_default(),
        )),
        _ => None,
    }
}
