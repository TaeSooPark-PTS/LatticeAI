//! Takes orders from the application and runs them side by side.

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use protocol::daemon::{
    Component, Finished, FromDaemon, Start, ToDaemon, CHUNK_BYTES, DAEMON_PROTOCOL, MAX_INSTANCES,
    MAX_WAITING,
};
use protocol::manifest::{Capabilities, Limits};
use protocol::types::{Bytes, Content, ErrorCode, Outcome, PackError, PackResult, Request};
use protocol::wire::{read_frame, write_frame, HostCall, InvocationId, Link, Notice, RemoteHost};
use serde_json::Value;
use wasmtime::Engine;

use crate::bridge::{invoke, EPOCH_TICK};
use crate::cache::engine_id;
use crate::engine::{engine, Components};

/// Room for the engine, the bridge and the stack of the component itself.
const WORKER_STACK: usize = 8 * 1024 * 1024;

type Failed = Box<dyn std::error::Error + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What all runs share.
struct Shared {
    output: Mutex<Box<dyn Write + Send>>,
    asks: Mutex<HashMap<u64, Sender<PackResult<Value>>>>,
    next_ask: AtomicU64,
    components: Components,
    clock: Clock,
}

impl Shared {
    fn send(&self, message: &FromDaemon) -> std::io::Result<()> {
        write_frame(&mut *lock(&self.output), message)
    }
}

/// Moves the engine's clock while something runs, and sleeps otherwise.
#[derive(Default)]
struct Clock {
    running: Mutex<usize>,
    changed: Condvar,
}

impl Clock {
    fn tick(&self, engine: &Engine) {
        loop {
            let mut running = lock(&self.running);
            while *running == 0 {
                running = self
                    .changed
                    .wait(running)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            drop(running);
            std::thread::sleep(EPOCH_TICK);
            engine.increment_epoch();
        }
    }

    /// The clock moves until the answer is dropped.
    fn start(&self) -> Ticking<'_> {
        *lock(&self.running) += 1;
        self.changed.notify_one();
        Ticking(self)
    }
}

struct Ticking<'a>(&'a Clock);

impl Drop for Ticking<'_> {
    fn drop(&mut self) {
        *lock(&self.0.running) -= 1;
    }
}

enum Event {
    Message(ToDaemon),
    /// The application is gone, or sent something unreadable.
    Closed,
    Finished(InvocationId),
}

struct Work {
    invocation: InvocationId,
    component: Component,
    run: Option<Run>,
    cancelled: Arc<AtomicBool>,
}

struct Run {
    capabilities: Box<Capabilities>,
    limits: Limits,
    request: Box<Request>,
}

/// The application, as one run sees it.
struct Caller {
    shared: Arc<Shared>,
    invocation: InvocationId,
    cancelled: Arc<AtomicBool>,
}

impl Link for Caller {
    fn ask(&self, call: HostCall) -> PackResult<Value> {
        let id = self.shared.next_ask.fetch_add(1, Ordering::Relaxed);
        let (sender, answer) = channel();
        lock(&self.shared.asks).insert(id, sender);
        let sent = self.shared.send(&FromDaemon::Ask {
            id,
            invocation: self.invocation,
            call,
        });
        if let Err(error) = sent {
            lock(&self.shared.asks).remove(&id);
            return Err(PackError::new(ErrorCode::LimitExceeded, error.to_string()));
        }
        answer
            .recv()
            .unwrap_or_else(|_| Err(PackError::new(ErrorCode::Unavailable, "nobody answers")))
    }

    fn notify(&self, notice: Notice) {
        self.shared
            .send(&FromDaemon::Notice {
                invocation: self.invocation,
                notice,
            })
            .unwrap_or_default();
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

/// Reports the end of a run even when its thread panics.
struct Ending {
    shared: Arc<Shared>,
    events: Sender<Event>,
    invocation: InvocationId,
    result: Option<PackResult<Finished>>,
}

impl Ending {
    fn after(mut self, work: impl FnOnce() -> PackResult<Finished>) {
        self.result = Some(work());
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        let result = self
            .result
            .take()
            .unwrap_or_else(|| Err(PackError::internal("the plugin host failed")))
            .unwrap_or_else(Finished::Failed);
        let done = |result| FromDaemon::Done {
            invocation: self.invocation,
            result,
        };
        if let Err(error) = self.shared.send(&done(result)) {
            let error = PackError::new(ErrorCode::LimitExceeded, error.to_string());
            self.shared
                .send(&done(Finished::Failed(error)))
                .unwrap_or_default();
        }
        self.events
            .send(Event::Finished(self.invocation))
            .unwrap_or_default();
    }
}

fn work(shared: &Arc<Shared>, work: Work) -> PackResult<Finished> {
    let prepared = shared.components.get(&work.component)?;
    let Some(run) = work.run else {
        return Ok(Finished::Prepared);
    };
    if work.cancelled.load(Ordering::Acquire) {
        return Err(cancelled());
    }
    let invocation = work.invocation;
    shared
        .send(&FromDaemon::Started { invocation })
        .map_err(|error| PackError::internal(error.to_string()))?;
    let host = Arc::new(RemoteHost(Caller {
        shared: Arc::clone(shared),
        invocation,
        cancelled: work.cancelled,
    }));
    let ticking = shared.clock.start();
    let outcome = invoke(
        &prepared,
        host,
        &run.capabilities,
        &run.limits,
        &run.request,
    );
    drop(ticking);
    shared.components.touch(&work.component.sha256);
    send_files(shared, invocation, &run.limits, outcome?)
        .map(|outcome| Finished::Outcome(Box::new(outcome)))
}

fn cancelled() -> PackError {
    PackError::new(ErrorCode::Cancelled, "stopped")
}

/// Sends the content of the output files ahead, because a message has a largest size.
fn send_files(
    shared: &Shared,
    invocation: InvocationId,
    limits: &Limits,
    mut outcome: Outcome,
) -> PackResult<Outcome> {
    let mut contents = Vec::with_capacity(outcome.files.len());
    for file in &mut outcome.files {
        match std::mem::replace(&mut file.content, Content::Inline(Bytes(Vec::new()))) {
            Content::Inline(bytes) => contents.push(bytes.0),
            Content::File(_) => return Err(PackError::internal("a WASM pack has no work folder")),
        }
    }
    let total: u64 = contents.iter().map(|bytes| bytes.len() as u64).sum();
    let most = u64::from(limits.output_mib) * 1024 * 1024;
    if total > most {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!("the output has {total} bytes; the limit is {most}"),
        ));
    }
    for (file, content) in contents.iter().enumerate() {
        let empty = content.is_empty().then_some(&[][..]);
        for part in content.chunks(CHUNK_BYTES).chain(empty) {
            shared
                .send(&FromDaemon::Chunk {
                    invocation,
                    file,
                    bytes: Bytes(part.to_vec()),
                })
                .map_err(|error| PackError::internal(error.to_string()))?;
        }
    }
    Ok(outcome)
}

/// Runs until the application closes `input` or nothing happened for a while.
pub fn serve(
    mut input: impl Read + Send + 'static,
    output: impl Write + Send + 'static,
) -> Result<(), Failed> {
    let Some(ToDaemon::Start(start)) = read_frame(&mut input)? else {
        return Err("the first message must be `start`".into());
    };
    if start.protocol != DAEMON_PROTOCOL {
        return Err(format!("unknown protocol version {}", start.protocol).into());
    }
    let key: [u8; 32] = start
        .cache_key
        .0
        .as_slice()
        .try_into()
        .map_err(|_| "the cache key must have 32 bytes")?;
    let engine = engine(start.max_instances)?;
    let id = engine_id(&engine);
    let shared = Arc::new(Shared {
        output: Mutex::new(Box::new(output)),
        asks: Mutex::default(),
        next_ask: AtomicU64::new(1),
        components: Components::new(engine, start.cache_dir.clone(), key),
        clock: Clock::default(),
    });
    shared.send(&FromDaemon::Ready {
        protocol: DAEMON_PROTOCOL,
        engine: id,
    })?;
    let (events, inbox) = channel();
    let clock = Arc::clone(&shared);
    std::thread::Builder::new()
        .name("clock".into())
        .spawn(move || clock.clock.tick(clock.components.engine()))?;
    let reader = Arc::clone(&shared);
    let messages = events.clone();
    std::thread::Builder::new()
        .name("reader".into())
        .spawn(move || read_all(&reader, input, &messages))?;
    Schedule {
        places: start.max_instances.clamp(1, MAX_INSTANCES) as usize,
        shared,
        events,
        waiting: VecDeque::new(),
        running: HashMap::new(),
    }
    .run(&inbox, &start)
}

/// Answers go straight to the run that waits for them; everything else is scheduled.
fn read_all(shared: &Shared, mut input: impl Read, events: &Sender<Event>) {
    while let Ok(Some(message)) = read_frame::<ToDaemon>(&mut input) {
        let ToDaemon::Answer { id, answer } = message else {
            if events.send(Event::Message(message)).is_err() {
                return;
            }
            continue;
        };
        if let Some(waiting) = lock(&shared.asks).remove(&id) {
            waiting.send(answer.into()).unwrap_or_default();
        }
    }
    events.send(Event::Closed).unwrap_or_default();
}

struct Schedule {
    places: usize,
    shared: Arc<Shared>,
    events: Sender<Event>,
    waiting: VecDeque<Work>,
    running: HashMap<InvocationId, Arc<AtomicBool>>,
}

impl Schedule {
    fn run(mut self, inbox: &Receiver<Event>, start: &Start) -> Result<(), Failed> {
        let component_idle = Duration::from_millis(start.component_idle_ms);
        let process_idle = Duration::from_millis(start.process_idle_ms);
        let mut quiet_since = Instant::now();
        loop {
            let until_forget = self.shared.components.forget_idle(component_idle);
            let quiet = self.running.is_empty() && self.waiting.is_empty();
            if !quiet {
                quiet_since = Instant::now();
            }
            let until_exit = process_idle.saturating_sub(quiet_since.elapsed());
            if quiet && until_exit.is_zero() {
                self.shared.send(&FromDaemon::Closing)?;
                return Ok(());
            }
            let wait = until_forget
                .unwrap_or(process_idle)
                .min(until_exit)
                .max(EPOCH_TICK);
            match inbox.recv_timeout(wait) {
                Ok(Event::Message(message)) => {
                    self.take(message)?;
                    quiet_since = Instant::now();
                }
                Ok(Event::Finished(invocation)) => {
                    self.running.remove(&invocation);
                    quiet_since = Instant::now();
                }
                Ok(Event::Closed) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
            }
            while self.running.len() < self.places {
                let Some(work) = self.waiting.pop_front() else {
                    break;
                };
                self.start(work)?;
            }
        }
    }

    fn take(&mut self, message: ToDaemon) -> Result<(), Failed> {
        let (invocation, component, run) = match message {
            ToDaemon::Prepare {
                invocation,
                component,
            } => (invocation, component, None),
            ToDaemon::Invoke {
                invocation,
                component,
                capabilities,
                limits,
                request,
            } => {
                let run = Run {
                    capabilities,
                    limits,
                    request,
                };
                (invocation, component, Some(run))
            }
            ToDaemon::Cancel { invocation } => return self.cancel(invocation),
            ToDaemon::Start(_) | ToDaemon::Answer { .. } => return Err("unexpected message".into()),
        };
        if self.waiting.len() >= MAX_WAITING {
            let error = PackError::new(ErrorCode::Unavailable, "too many packs run already");
            return self.refuse(invocation, error);
        }
        self.waiting.push_back(Work {
            invocation,
            component,
            run,
            cancelled: Arc::default(),
        });
        Ok(())
    }

    fn refuse(&self, invocation: InvocationId, error: PackError) -> Result<(), Failed> {
        self.shared.send(&FromDaemon::Done {
            invocation,
            result: Finished::Failed(error),
        })?;
        Ok(())
    }

    fn cancel(&mut self, invocation: InvocationId) -> Result<(), Failed> {
        if let Some(flag) = self.running.get(&invocation) {
            flag.store(true, Ordering::Release);
        }
        let before = self.waiting.len();
        self.waiting.retain(|work| work.invocation != invocation);
        if self.waiting.len() < before {
            return self.refuse(invocation, cancelled());
        }
        Ok(())
    }

    fn start(&mut self, job: Work) -> Result<(), Failed> {
        self.running
            .insert(job.invocation, Arc::clone(&job.cancelled));
        let shared = Arc::clone(&self.shared);
        let ending = Ending {
            shared: Arc::clone(&self.shared),
            events: self.events.clone(),
            invocation: job.invocation,
            result: None,
        };
        std::thread::Builder::new()
            .name("pack".into())
            .stack_size(WORKER_STACK)
            .spawn(move || ending.after(|| work(&shared, job)))?;
        Ok(())
    }
}
