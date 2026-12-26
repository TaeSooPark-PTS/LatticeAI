//! One life of the daemon, seen from the host.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use lattice_base::runtime::lock;
use lattice_ipc_proto::{read_frame, write_frame};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{mpsc, oneshot, Notify, Semaphore};
use tokio::task::JoinSet;

use super::link::EgressdProgram;
use super::wire::{broken, chunk_length, packet, Answer, FromDaemon, ToDaemon, PROTOCOL, WINDOW};
use super::ACK_LIMIT;
use crate::credentials::Vault;
use crate::fault::{Fault, FaultKind};
use crate::permit::PermitTerms;

const GREETING_LIMIT: Duration = Duration::from_secs(10);
const REAP_LIMIT: Duration = Duration::from_secs(2);

/// Settings of the system that decide how a connection is made.
const PASSED_ON: [&str; 14] = [
    "ALL_PROXY",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "SSL_CERT_DIR",
    "SSL_CERT_FILE",
    "SystemRoot",
    "WINDIR",
    "all_proxy",
    "https_proxy",
    "http_proxy",
    "no_proxy",
    "TMPDIR",
    "TEMP",
];

pub(super) fn unavailable(detail: impl Into<String>) -> Fault {
    Fault::new(FaultKind::Program, detail)
}

/// Content of a response on its way to the caller.
pub(super) enum Part {
    Chunk(Bytes),
    End,
    Failed(Fault),
}

struct Outbound {
    answer: Option<oneshot::Sender<Result<Answer, Fault>>>,
    parts: mpsc::Sender<Part>,
    window: Arc<Semaphore>,
}

impl Outbound {
    fn fail(mut self, fault: Fault) {
        match self.answer.take() {
            Some(answer) => {
                let _ = answer.send(Err(fault));
            }
            None => {
                let _ = self.parts.try_send(Part::Failed(fault));
            }
        }
        self.window.close();
    }
}

/// Short messages that must overtake content, gathered without waiting.
#[derive(Default)]
struct Board {
    taken: BTreeMap<u64, usize>,
    closed: Vec<u64>,
    revoke: bool,
}

/// What the pumps and the open streams share.
pub(super) struct Shared {
    streams: Mutex<HashMap<u64, Outbound>>,
    board: Mutex<Board>,
    posted: Notify,
    alive: AtomicBool,
    acknowledged: Mutex<Option<oneshot::Sender<()>>>,
}

impl Shared {
    pub(super) fn took(&self, id: u64) {
        *lock(&self.board).taken.entry(id).or_default() += 1;
        self.posted.notify_one();
    }

    pub(super) fn close(&self, id: u64) {
        if lock(&self.streams).remove(&id).is_some() {
            lock(&self.board).closed.push(id);
            self.posted.notify_one();
        }
    }

    fn fail_all(&self, fault: &Fault) -> usize {
        self.alive.store(false, Ordering::Release);
        let streams: Vec<Outbound> = lock(&self.streams).drain().map(|(_, s)| s).collect();
        let closed = streams.len();
        for stream in streams {
            stream.fail(fault.clone());
        }
        closed
    }

    fn receive(&self, id: u64, part: Part) -> Result<(), Fault> {
        let mut streams = lock(&self.streams);
        let last = !matches!(part, Part::Chunk(_));
        let Some(stream) = streams.get_mut(&id) else {
            return Ok(());
        };
        match part {
            Part::Failed(fault) => {
                if let Some(stream) = streams.remove(&id) {
                    stream.fail(fault);
                }
            }
            part => {
                let full = matches!(
                    stream.parts.try_send(part),
                    Err(mpsc::error::TrySendError::Full(_))
                );
                if full {
                    return Err(broken("the daemon sent too much at once"));
                }
                if last {
                    streams.remove(&id);
                }
            }
        }
        Ok(())
    }

    fn answered(&self, answer: Answer) {
        let waiting = lock(&self.streams)
            .get_mut(&answer.id)
            .and_then(|stream| stream.answer.take());
        if let Some(waiting) = waiting {
            let _ = waiting.send(Ok(answer));
        }
    }
}

/// One request that the daemon is about to serve.
pub(super) struct Ticket {
    pub(super) id: u64,
    pub(super) answer: oneshot::Receiver<Result<Answer, Fault>>,
    pub(super) parts: mpsc::Receiver<Part>,
    pub(super) window: Arc<Semaphore>,
}

type SharedChild = Arc<tokio::sync::Mutex<Child>>;

pub(super) struct Session {
    pub(super) shared: Arc<Shared>,
    pub(super) generation: u64,
    content: mpsc::Sender<Vec<u8>>,
    child: SharedChild,
    confirmed: Mutex<Option<oneshot::Receiver<()>>>,
    kept: Mutex<HashMap<String, u64>>,
    next_id: AtomicU64,
    _pumps: JoinSet<()>,
}

/// How a session ended.
pub(super) struct Closing {
    pub(super) acknowledged: bool,
    pub(super) closed: usize,
    pub(super) gone: bool,
}

impl Session {
    /// Starts the pinned program and hands it the terms of the current permits.
    pub(super) async fn start(program: &EgressdProgram, terms: PermitTerms) -> Result<Self, Fault> {
        let (path, pin) = (program.path.clone(), program.pin);
        let genuine = tokio::task::spawn_blocking(move || pin.matches(&path)).await;
        if !genuine.unwrap_or(false) {
            return Err(unavailable("lattice-egressd is missing or was changed"));
        }
        let mut child = command(&program.path)
            .spawn()
            .map_err(|_| unavailable("lattice-egressd did not start"))?;
        let greeted = tokio::time::timeout(GREETING_LIMIT, greet(&mut child, program, terms)).await;
        let (input, output, generation) = match greeted {
            Ok(Ok(pipes)) => pipes,
            Ok(Err(fault)) => {
                let _ = child.kill().await;
                return Err(fault);
            }
            Err(_) => {
                let _ = child.kill().await;
                return Err(unavailable("lattice-egressd did not answer"));
            }
        };
        let (acknowledged, confirmed) = oneshot::channel();
        let shared = Arc::new(Shared {
            streams: Mutex::default(),
            board: Mutex::default(),
            posted: Notify::new(),
            alive: AtomicBool::new(true),
            acknowledged: Mutex::new(Some(acknowledged)),
        });
        let (content, queued) = mpsc::channel(WINDOW);
        let mut pumps = JoinSet::new();
        pumps.spawn(write_pump(Arc::clone(&shared), input, queued));
        let child = Arc::new(tokio::sync::Mutex::new(child));
        pumps.spawn(read_pump(Arc::clone(&shared), output, Arc::clone(&child)));
        Ok(Self {
            shared,
            generation,
            content,
            child,
            confirmed: Mutex::new(Some(confirmed)),
            kept: Mutex::default(),
            next_id: AtomicU64::new(1),
            _pumps: pumps,
        })
    }

    pub(super) fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }

    pub(super) fn ticket(&self) -> Result<Ticket, Fault> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        let (parts, received) = mpsc::channel(WINDOW + 2);
        let window = Arc::new(Semaphore::new(WINDOW));
        let mut streams = lock(&self.shared.streams);
        if !self.is_alive() {
            return Err(unavailable("lattice-egressd has ended"));
        }
        streams.insert(
            id,
            Outbound {
                answer: Some(answer),
                parts,
                window: Arc::clone(&window),
            },
        );
        Ok(Ticket {
            id,
            answer: answered,
            parts: received,
            window,
        })
    }

    pub(super) async fn say(&self, frame: &ToDaemon, content: &[u8]) -> Result<(), Fault> {
        send(&self.content, frame, content).await
    }

    pub(super) fn sender(&self) -> mpsc::Sender<Vec<u8>> {
        self.content.clone()
    }

    /// Gives the daemon the credential if it does not hold the current value.
    pub(super) async fn provide(&self, vault: &Vault, name: &str) -> Result<(), Fault> {
        let missing = || Fault::new(FaultKind::Credential, "there is no such credential");
        let (version, credential) = vault.versioned(name).ok_or_else(missing)?;
        if lock(&self.kept).get(name) == Some(&version) {
            return Ok(());
        }
        self.say(&ToDaemon::Keep(credential), &[]).await?;
        lock(&self.kept).insert(name.to_owned(), version);
        Ok(())
    }

    /// Ends every stream, asks the daemon to close its connections, and kills
    /// it when it does not confirm in time.
    pub(super) async fn end(&self, began: Instant) -> Closing {
        let was_alive = self.is_alive();
        let closed = self.shared.fail_all(&Fault::revoked());
        let confirmed = lock(&self.confirmed).take();
        lock(&self.shared.board).revoke = true;
        self.shared.posted.notify_one();
        let left = || ACK_LIMIT.saturating_sub(began.elapsed());
        let acknowledged = match confirmed {
            Some(confirmed) if was_alive => {
                matches!(tokio::time::timeout(left(), confirmed).await, Ok(Ok(())))
            }
            _ => false,
        };
        let mut child = self.child.lock().await;
        let left = tokio::time::timeout(left(), child.wait()).await;
        let gone = acknowledged && matches!(left, Ok(Ok(_)));
        if !gone {
            let _ = child.start_kill();
            let reaped = tokio::time::timeout(REAP_LIMIT, child.wait()).await;
            return Closing {
                acknowledged,
                closed,
                gone: matches!(reaped, Ok(Ok(_))),
            };
        }
        Closing {
            acknowledged,
            closed,
            gone,
        }
    }

    pub(super) async fn pid(&self) -> Option<u32> {
        self.child.lock().await.id()
    }
}

pub(super) async fn send(
    queue: &mpsc::Sender<Vec<u8>>,
    frame: &ToDaemon,
    content: &[u8],
) -> Result<(), Fault> {
    queue
        .send(packet(frame, content)?)
        .await
        .map_err(|_| unavailable("lattice-egressd has ended"))
}

fn command(path: &Path) -> Command {
    let mut command = Command::new(path);
    command
        .env_clear()
        .envs(
            PASSED_ON
                .iter()
                .filter_map(|name| std::env::var_os(name).map(|value| (name, value))),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Checks the running program before it learns anything, then greets it.
async fn greet(
    child: &mut Child,
    program: &EgressdProgram,
    terms: PermitTerms,
) -> Result<(ChildStdin, ChildStdout, u64), Fault> {
    let silent = || unavailable("lattice-egressd did not answer");
    let pid = child.id().ok_or_else(silent)?;
    let (path, pin) = (program.path.clone(), program.pin);
    let genuine = tokio::task::spawn_blocking(move || pin.matches_process(pid, &path)).await;
    if !genuine.unwrap_or(false) {
        return Err(unavailable("lattice-egressd was changed while it started"));
    }
    let (Some(mut input), Some(mut output)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(silent());
    };
    let generation = terms.generation;
    let hello = ToDaemon::Hello {
        protocol: PROTOCOL,
        terms,
    };
    write_frame(&mut input, &hello).await.map_err(broken)?;
    match read_frame(&mut output).await.map_err(broken)? {
        Some(FromDaemon::Ready {
            protocol: PROTOCOL,
            pid: told,
        }) if told == pid => Ok((input, output, generation)),
        _ => Err(silent()),
    }
}

/// Writes the short messages first, and content when there are none.
async fn write_pump(
    shared: Arc<Shared>,
    mut input: ChildStdin,
    mut queued: mpsc::Receiver<Vec<u8>>,
) {
    loop {
        let (packets, revoked) = urgent(&shared);
        for packet in &packets {
            if input.write_all(packet).await.is_err() {
                return;
            }
        }
        if revoked {
            let _ = input.flush().await;
            // WHY: closing the pipe would end the daemon before it confirms.
            std::future::pending::<()>().await;
        }
        tokio::select! {
            biased;
            () = shared.posted.notified() => {}
            packet = queued.recv() => {
                let Some(packet) = packet else { return };
                if input.write_all(&packet).await.is_err() {
                    return;
                }
            }
        }
    }
}

fn urgent(shared: &Shared) -> (Vec<Vec<u8>>, bool) {
    let board = std::mem::take(&mut *lock(&shared.board));
    if board.revoke {
        return (packet(&ToDaemon::Revoke, &[]).into_iter().collect(), true);
    }
    let taken = board
        .taken
        .into_iter()
        .map(|(id, chunks)| ToDaemon::Took { id, chunks });
    let closed = board.closed.into_iter().map(|id| ToDaemon::Close { id });
    let packets = taken
        .chain(closed)
        .filter_map(|frame| packet(&frame, &[]).ok())
        .collect();
    (packets, false)
}

/// Follows the daemon until it ends, or ends it when it breaks the protocol.
async fn read_pump(shared: Arc<Shared>, mut output: ChildStdout, child: SharedChild) {
    let fault = match read_all(&shared, &mut output).await {
        Ok(()) => unavailable("lattice-egressd has ended"),
        Err(fault) => fault,
    };
    shared.fail_all(&fault);
    let mut child = child.lock().await;
    let _ = child.start_kill();
    let _ = child.wait().await;
}

async fn read_all(shared: &Shared, output: &mut ChildStdout) -> Result<(), Fault> {
    while let Some(frame) = read_frame(output).await.map_err(broken)? {
        match frame {
            FromDaemon::Ready { .. } => return Err(broken("the daemon greeted twice")),
            FromDaemon::Answer(answer) => shared.answered(*answer),
            FromDaemon::Down { id, len } => {
                let mut content = vec![0u8; chunk_length(len)?];
                let read: io::Result<usize> = output.read_exact(&mut content).await;
                read.map_err(broken)?;
                shared.receive(id, Part::Chunk(content.into()))?;
            }
            FromDaemon::End { id } => shared.receive(id, Part::End)?,
            FromDaemon::Failed { id, fault } => shared.receive(id, Part::Failed(fault))?,
            FromDaemon::Took { id, chunks } => {
                if let Some(stream) = lock(&shared.streams).get(&id) {
                    stream.window.add_permits(chunks.min(WINDOW));
                }
            }
            FromDaemon::Revoked { .. } => {
                if let Some(acknowledged) = lock(&shared.acknowledged).take() {
                    let _ = acknowledged.send(());
                }
            }
        }
    }
    Ok(())
}
