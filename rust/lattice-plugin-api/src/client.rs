//! Starts `lattice-pluginhostd` when a pack runs, and talks to it.
//!
//! There is no process until the first run, and it ends by itself when nothing runs any more.

use std::collections::HashMap;
use std::io::{BufReader, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::daemon::{Component, Finished, FromDaemon, Start, ToDaemon, DAEMON_PROTOCOL};
use crate::host::Host;
use crate::manifest::Manifest;
use crate::types::{Bytes, Content, ErrorCode, Outcome, PackError, PackResult, Request};
use crate::wire::{check_outcome, dispatch, read_frame, write_frame, Notice};

/// How often a waiting caller looks whether its owner gave up.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Time for starting the process, and for compiling, on top of a pack's own limit.
const START_LIMIT: Duration = Duration::from_secs(20);
const EXTRA_LIMIT: Duration = Duration::from_secs(120);

/// Where the program is and how it runs.
#[derive(Debug, Clone)]
pub struct Settings {
    pub program: PathBuf,
    pub cache_dir: PathBuf,
    /// Secret of this installation.
    pub cache_key: [u8; 32],
    /// See [`crate::daemon::instances_for_memory`].
    pub max_instances: u32,
    pub component_idle: Duration,
    pub process_idle: Duration,
}

impl Settings {
    pub fn new(program: PathBuf, cache_dir: PathBuf, cache_key: [u8; 32], memory: u64) -> Self {
        Self {
            program,
            cache_dir,
            cache_key,
            max_instances: crate::daemon::instances_for_memory(memory),
            component_idle: Duration::from_secs(30),
            process_idle: Duration::from_secs(120),
        }
    }
}

/// Adds what the operating system needs around the process, for example a sandbox. It gets the
/// command before the pipes are set.
pub type Confine = dyn Fn(&mut Command) -> std::io::Result<()> + Send + Sync;

/// The plugin host as the application sees it: one process at most, started when needed.
pub struct PluginHost {
    settings: Settings,
    confine: Option<Box<Confine>>,
    current: Mutex<Option<Arc<Connection>>>,
    next: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn stopped() -> PackError {
    PackError::new(ErrorCode::Unavailable, "the plugin host stopped")
}

enum Event {
    Message(Box<FromDaemon>),
    /// The process ended.
    Gone,
}

enum Failure {
    /// Nothing happened yet, so the run may go to a new process.
    NotStarted,
    Final(PackError),
}

impl From<PackError> for Failure {
    fn from(error: PackError) -> Self {
        Self::Final(error)
    }
}

impl PluginHost {
    pub fn new(settings: Settings) -> Self {
        Self {
            settings,
            confine: None,
            current: Mutex::default(),
            next: AtomicU64::new(1),
        }
    }

    #[must_use]
    pub fn confined(mut self, confine: Box<Confine>) -> Self {
        self.confine = Some(confine);
        self
    }

    /// Process id while the process runs.
    pub fn process_id(&self) -> Option<u32> {
        lock(&self.current)
            .as_ref()
            .filter(|connection| connection.is_open())
            .map(|connection| connection.process)
    }

    /// Ends the process. Running packs fail with `unavailable`.
    pub fn stop(&self) {
        if let Some(connection) = lock(&self.current).take() {
            connection.kill();
        }
    }

    /// Compiles a component, so that its first run starts fast. Called after an installation.
    pub fn prepare(&self, component: &Component) -> PackResult<()> {
        self.with_connection(|connection, invocation| {
            let deadline = Instant::now() + EXTRA_LIMIT;
            let message = ToDaemon::Prepare {
                invocation,
                component: component.clone(),
            };
            let talk = connection.begin(invocation, &message)?;
            match talk.finish(None, deadline)? {
                Finished::Prepared => Ok(()),
                Finished::Failed(error) => Err(error.into()),
                Finished::Outcome(_) => Err(PackError::internal("unexpected answer").into()),
            }
        })
    }

    /// Runs one action and waits for its result.
    ///
    /// `host` answers what the pack asks for, on this thread. The caller has checked that this
    /// person may run the action; the manifest is enforced here and in the process.
    pub fn invoke(
        &self,
        manifest: &Manifest,
        component: &Component,
        request: &Request,
        host: &dyn Host,
    ) -> PackResult<Outcome> {
        let action = manifest
            .check_call(
                &request.action,
                &request.input,
                request
                    .blobs
                    .iter()
                    .map(|blob| (blob.slot.as_str(), blob.media_type.as_str())),
            )
            .map_err(|error| PackError::invalid(error.message).at(error.path))?;
        let outcome = self.with_connection(|connection, invocation| {
            let message = ToDaemon::Invoke {
                invocation,
                component: component.clone(),
                capabilities: Box::new(manifest.capabilities.clone()),
                limits: manifest.limits,
                request: Box::new(request.clone()),
            };
            let limit = Duration::from_millis(manifest.limits.timeout_ms.into()) + EXTRA_LIMIT;
            let mut talk = connection.begin(invocation, &message)?;
            talk.most_bytes = u64::from(manifest.limits.output_mib) * 1024 * 1024;
            match talk.finish(Some(host), Instant::now() + limit)? {
                Finished::Outcome(outcome) => Ok(*outcome),
                Finished::Failed(error) => Err(error.into()),
                Finished::Prepared => Err(PackError::internal("unexpected answer").into()),
            }
        })?;
        check_outcome(manifest, action, &outcome, |_| {
            Err(PackError::internal("a WASM pack has no work folder"))
        })?;
        Ok(outcome)
    }

    fn with_connection<T>(
        &self,
        run: impl Fn(&Arc<Connection>, u64) -> Result<T, Failure>,
    ) -> PackResult<T> {
        for _ in 0..3 {
            let connection = self.connection()?;
            let invocation = self.next.fetch_add(1, Ordering::Relaxed);
            match run(&connection, invocation) {
                Ok(value) => return Ok(value),
                Err(Failure::Final(error)) => return Err(error),
                Err(Failure::NotStarted) => connection.close(),
            }
        }
        Err(stopped())
    }

    fn connection(&self) -> PackResult<Arc<Connection>> {
        let mut current = lock(&self.current);
        if let Some(connection) = current.as_ref().filter(|connection| connection.is_open()) {
            return Ok(Arc::clone(connection));
        }
        let connection = self.start()?;
        *current = Some(Arc::clone(&connection));
        Ok(connection)
    }

    fn start(&self) -> PackResult<Arc<Connection>> {
        let failed = |error: std::io::Error| {
            PackError::new(
                ErrorCode::Unavailable,
                format!("cannot start the plugin host: {error}"),
            )
        };
        let mut command = Command::new(&self.settings.program);
        command.env_clear();
        #[cfg(windows)]
        for name in ["SystemRoot", "TEMP", "TMP"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        if let Some(confine) = &self.confine {
            confine(&mut command).map_err(failed)?;
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(failed(ErrorKind::BrokenPipe.into()));
        };
        let connection = Arc::new(Connection {
            process: child.id(),
            input: Mutex::new(Some(input)),
            child: Mutex::new(child),
            waiting: Mutex::default(),
            open: AtomicBool::new(true),
        });
        let (ready, greeting) = channel();
        let reader = Arc::clone(&connection);
        std::thread::Builder::new()
            .name("plugin-host-reader".into())
            .spawn(move || reader.read_all(BufReader::new(output), &ready))
            .map_err(failed)?;
        let hello = connection
            .send(&ToDaemon::Start(Start {
                protocol: DAEMON_PROTOCOL,
                cache_dir: self.settings.cache_dir.clone(),
                cache_key: Bytes(self.settings.cache_key.to_vec()),
                max_instances: self.settings.max_instances,
                component_idle_ms: millis(self.settings.component_idle),
                process_idle_ms: millis(self.settings.process_idle),
            }))
            .and_then(|()| greeting.recv_timeout(START_LIMIT).map_err(|_| stopped()));
        match hello {
            Ok(DAEMON_PROTOCOL) => Ok(connection),
            Ok(other) => {
                connection.kill();
                Err(PackError::new(
                    ErrorCode::Unavailable,
                    format!("the plugin host speaks version {other}, not {DAEMON_PROTOCOL}"),
                ))
            }
            Err(error) => {
                connection.kill();
                Err(error)
            }
        }
    }
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        self.stop();
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

struct Connection {
    process: u32,
    child: Mutex<Child>,
    input: Mutex<Option<ChildStdin>>,
    waiting: Mutex<HashMap<u64, Sender<Event>>>,
    open: AtomicBool,
}

impl Connection {
    fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    fn send(&self, message: &ToDaemon) -> PackResult<()> {
        let mut input = lock(&self.input);
        let writer = input.as_mut().ok_or_else(stopped)?;
        send_frame(writer, message)
    }

    /// Takes no new runs. The process sees the closed pipe and ends.
    fn close(&self) {
        self.open.store(false, Ordering::Release);
    }

    fn kill(&self) {
        self.close();
        lock(&self.input).take();
        drop(lock(&self.child).kill());
    }

    /// Runs on its own thread until the process ends, then collects it.
    fn read_all(&self, mut output: impl Read, ready: &Sender<u32>) {
        while let Ok(Some(message)) = read_frame::<FromDaemon>(&mut output) {
            let invocation = match &message {
                FromDaemon::Ready { protocol, .. } => {
                    ready.send(*protocol).unwrap_or_default();
                    continue;
                }
                FromDaemon::Closing => {
                    self.close();
                    continue;
                }
                FromDaemon::Started { invocation }
                | FromDaemon::Ask { invocation, .. }
                | FromDaemon::Notice { invocation, .. }
                | FromDaemon::Chunk { invocation, .. }
                | FromDaemon::Done { invocation, .. } => *invocation,
            };
            if let Some(waiting) = lock(&self.waiting).get(&invocation) {
                drop(waiting.send(Event::Message(Box::new(message))));
            }
        }
        self.kill();
        for (_, waiting) in lock(&self.waiting).drain() {
            drop(waiting.send(Event::Gone));
        }
        drop(lock(&self.child).wait());
    }

    fn begin(self: &Arc<Self>, invocation: u64, message: &ToDaemon) -> Result<Talk, Failure> {
        let (sender, events) = channel();
        lock(&self.waiting).insert(invocation, sender);
        let talk = Talk {
            connection: Arc::clone(self),
            invocation,
            events,
            most_bytes: 0,
        };
        match self.send(message) {
            Ok(()) if self.is_open() => Ok(talk),
            Err(error) if error.code == ErrorCode::LimitExceeded => Err(error.into()),
            _ => Err(Failure::NotStarted),
        }
    }
}

fn send_frame(writer: &mut impl Write, message: &ToDaemon) -> PackResult<()> {
    write_frame(writer, message).map_err(|error| match error.kind() {
        ErrorKind::InvalidData => PackError::new(ErrorCode::LimitExceeded, error.to_string()),
        _ => stopped(),
    })
}

/// One run, from the caller's side.
struct Talk {
    connection: Arc<Connection>,
    invocation: u64,
    events: Receiver<Event>,
    most_bytes: u64,
}

impl Drop for Talk {
    fn drop(&mut self) {
        lock(&self.connection.waiting).remove(&self.invocation);
    }
}

impl Talk {
    fn finish(&self, host: Option<&dyn Host>, deadline: Instant) -> Result<Finished, Failure> {
        let mut deadline = deadline;
        let mut started = false;
        let mut told = false;
        let mut files: Vec<Vec<u8>> = Vec::new();
        let mut received = 0_u64;
        loop {
            if !told && host.is_some_and(Host::cancelled) {
                told = true;
                self.connection.send(&ToDaemon::Cancel {
                    invocation: self.invocation,
                })?;
            }
            if Instant::now() > deadline {
                self.connection.kill();
                return Err(
                    PackError::new(ErrorCode::TimedOut, "the plugin host does not answer").into(),
                );
            }
            let message = match self.events.recv_timeout(CANCEL_POLL) {
                Ok(Event::Message(message)) => *message,
                Err(RecvTimeoutError::Timeout) => continue,
                Ok(Event::Gone) | Err(RecvTimeoutError::Disconnected) if started => {
                    return Err(stopped().into());
                }
                Ok(Event::Gone) | Err(RecvTimeoutError::Disconnected) => {
                    return Err(Failure::NotStarted);
                }
            };
            match message {
                FromDaemon::Started { .. } => started = true,
                FromDaemon::Ask { id, call, .. } => {
                    let asked = Instant::now();
                    let answer = host.map_or_else(
                        || Err(PackError::denied("nothing runs")),
                        |host| dispatch(host, call),
                    );
                    deadline += asked.elapsed();
                    self.answer(id, answer)?;
                }
                FromDaemon::Notice { notice, .. } => match (host, notice) {
                    (Some(host), Notice::Progress { permille, message }) => {
                        host.progress(permille, &message);
                    }
                    (Some(host), Notice::Log { level, message }) => host.log(level, &message),
                    _ => {}
                },
                FromDaemon::Chunk { file, bytes, .. } => {
                    received = received.saturating_add(bytes.0.len() as u64);
                    if received > self.most_bytes || file > files.len() {
                        self.connection.kill();
                        return Err(
                            PackError::new(ErrorCode::LimitExceeded, "too much output").into()
                        );
                    }
                    if file == files.len() {
                        files.push(Vec::new());
                    }
                    if let Some(all) = files.get_mut(file) {
                        all.extend_from_slice(&bytes.0);
                    }
                }
                FromDaemon::Done { result, .. } => return Ok(assemble(result, files)),
                FromDaemon::Ready { .. } | FromDaemon::Closing => {}
            }
        }
    }

    fn answer(&self, id: u64, answer: PackResult<serde_json::Value>) -> Result<(), Failure> {
        let message = ToDaemon::Answer {
            id,
            answer: answer.into(),
        };
        match self.connection.send(&message) {
            Err(error) if error.code == ErrorCode::LimitExceeded => self
                .connection
                .send(&ToDaemon::Answer {
                    id,
                    answer: Err(error).into(),
                })
                .map_err(Into::into),
            other => other.map_err(Into::into),
        }
    }
}

/// Puts the bytes that came as chunks back into the outcome.
fn assemble(result: Finished, files: Vec<Vec<u8>>) -> Finished {
    let Finished::Outcome(mut outcome) = result else {
        return result;
    };
    let mut files = files.into_iter();
    for file in &mut outcome.files {
        file.content = Content::Inline(Bytes(files.next().unwrap_or_default()));
    }
    Finished::Outcome(outcome)
}
