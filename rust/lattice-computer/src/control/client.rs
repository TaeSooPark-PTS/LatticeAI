//! The application's end of the control process.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use lattice_control_core::activity::Doing;
use lattice_control_core::protocol::{
    CaptureQuery, CapturedPicture, ControlCall, ControlMessage, ControlObservation, ControlReply,
    ControlStatus, ControlStep, Greeting, Numbered, ObserveQuery, StepOutcome, CONTROL_PROTOCOL,
};
use lattice_control_core::{AtomicKillSwitch, ControlPort, ScreenOutline};
use lattice_harness_api::computer::{KillSwitch, LogicalPoint};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use lattice_ipc_proto::{read_frame, write_frame};
use lattice_sys::backoff::Restarts;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;

const GREETING_LIMIT: Duration = Duration::from_secs(10);
/// Calls that may wait to be written.
const QUEUE: usize = 64;
const LOOK_LIMIT: Duration = Duration::from_secs(20);
/// A step may wait for a person to answer two panels.
const STEP_LIMIT: Duration = Duration::from_secs(180);

/// The number of every stop. Calls are numbered from one.
const STOP_CALL: u64 = 0;
/// How long the helper has to say that it stopped before it is ended.
const STOP_LIMIT: Duration = Duration::from_millis(1_000);

/// Both directions of a running control process.
pub struct Pipes {
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    pub child: Option<Child>,
}

/// Starts a control process.
pub trait Connector: Send + Sync + 'static {
    fn connect(&self) -> HarnessResult<Pipes>;
}

/// Starts the `lattice-control` program with only what it needs from the
/// environment.
pub struct HelperProgram {
    pub path: PathBuf,
}

impl Connector for HelperProgram {
    fn connect(&self) -> HarnessResult<Pipes> {
        let kept = ["HOME", "TMPDIR", "USER", "LANG", "__CF_USER_TEXT_ENCODING"];
        let environment = super::told(
            kept.into_iter()
                .chain(super::SESSION_VARIABLES.iter().copied()),
        );
        let mut child = tokio::process::Command::new(&self.path)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| {
                HarnessError::unsupported(format!(
                    "desktop control, because its helper did not start: {error}"
                ))
            })?;
        match (child.stdout.take(), child.stdin.take()) {
            (Some(reader), Some(writer)) => Ok(Pipes {
                reader: Box::new(reader),
                writer: Box::new(writer),
                child: Some(child),
            }),
            _ => Err(HarnessError::internal("the control helper has no pipes")),
        }
    }
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<HarnessResult<ControlReply>>>>>;

struct Link {
    out: mpsc::Sender<Numbered>,
    waiting: Waiting,
    open: Arc<AtomicBool>,
    greeting: Greeting,
    /// The reader and the writer, which end with the link.
    _pumps: JoinSet<()>,
}

/// The running helper, and what it said about being stopped. A plain thread
/// ends it when it does not answer, so that a stop needs neither the helper
/// nor the tasks of this program to be well.
#[derive(Default)]
struct Leash {
    child: Mutex<Option<Child>>,
    confirmed: Mutex<u64>,
    said: Condvar,
}

impl Leash {
    fn hold(&self, child: Option<Child>) {
        *lock(&self.child) = child;
    }

    fn confirm(&self) {
        *lock(&self.confirmed) += 1;
        self.said.notify_all();
    }

    /// Ends the helper unless it says within the limit that it stopped.
    fn stop(self: &Arc<Self>) {
        if lock(&self.child).is_none() {
            return;
        }
        let before = *lock(&self.confirmed);
        let leash = Arc::clone(self);
        let watch = std::thread::Builder::new()
            .name("lattice-control-stop".into())
            .spawn(move || {
                let confirmed = lock(&leash.confirmed);
                let (confirmed, _) = leash
                    .said
                    .wait_timeout_while(confirmed, STOP_LIMIT, |now| *now == before)
                    .unwrap_or_else(PoisonError::into_inner);
                if *confirmed == before {
                    leash.end();
                }
            });
        if watch.is_err() {
            self.end();
        }
    }

    fn end(&self) {
        if let Some(child) = lock(&self.child).as_mut() {
            // WHY: this only fails when the helper is gone already, which is what is wanted.
            let _gone = child.start_kill();
        }
    }
}

/// Talks to one control process and starts it again after it ended.
///
/// There is no way to act without the helper: when it cannot start or cannot
/// prove that it is cut off from the network, every call is refused.
pub struct ControlClient {
    connector: Box<dyn Connector>,
    switch: AtomicKillSwitch,
    link: tokio::sync::Mutex<Option<Arc<Link>>>,
    /// Counts the stops, apart from the calls so that no queue delays one.
    stop: watch::Sender<(u64, String)>,
    restarts: Mutex<Restarts>,
    helper_stopped: Arc<AtomicBool>,
    leash: Arc<Leash>,
    next: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unexpected() -> HarnessError {
    HarnessError::ipc("the control helper sent another kind of answer")
}

impl ControlClient {
    pub fn new(connector: impl Connector, switch: AtomicKillSwitch) -> Arc<Self> {
        let client = Arc::new(Self {
            connector: Box::new(connector),
            switch,
            link: tokio::sync::Mutex::new(None),
            stop: watch::Sender::default(),
            restarts: Mutex::default(),
            helper_stopped: Arc::default(),
            leash: Arc::default(),
            next: AtomicU64::new(1),
        });
        let (stop, stopped) = (client.stop.clone(), client.helper_stopped.clone());
        let leash = Arc::downgrade(&client.leash);
        client.switch.on_engage(move |reason| {
            stopped.store(true, Ordering::SeqCst);
            stop.send_modify(|(count, why)| {
                *count += 1;
                *why = reason.to_string();
            });
            if let Some(leash) = leash.upgrade() {
                leash.stop();
            }
        });
        client
    }

    pub fn switch(&self) -> &AtomicKillSwitch {
        &self.switch
    }

    async fn ask(
        &self,
        out: &mpsc::Sender<Numbered>,
        waiting: &Waiting,
        call: ControlCall,
        limit: Duration,
    ) -> HarnessResult<ControlReply> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tell, told) = oneshot::channel();
        lock(waiting).insert(id, tell);
        let ended = || HarnessError::ipc("the control helper ended");
        let answered = async {
            out.send(Numbered { id, call }).await.map_err(|_| ended())?;
            told.await.unwrap_or_else(|_| Err(ended()))
        };
        let answer = tokio::time::timeout(limit, answered).await;
        lock(waiting).remove(&id);
        answer.unwrap_or_else(|_| {
            Err(HarnessError::Timeout {
                operation: "control helper".into(),
                millis: limit.as_millis() as u64,
            })
        })
    }

    async fn open(&self) -> HarnessResult<Arc<Link>> {
        let Pipes {
            mut reader,
            mut writer,
            child,
        } = self.connector.connect()?;
        let (out, mut queue) = mpsc::channel::<Numbered>(QUEUE);
        let waiting = Waiting::default();
        let open = Arc::new(AtomicBool::new(true));
        let mut stops = self.stop.subscribe();
        let mut pumps = JoinSet::new();
        pumps.spawn(async move {
            loop {
                let call = tokio::select! {
                    biased;
                    Ok(()) = stops.changed() => {
                        let reason = stops.borrow_and_update().1.clone();
                        Numbered { id: STOP_CALL, call: ControlCall::Stop { reason } }
                    }
                    call = queue.recv() => match call {
                        Some(call) => call,
                        None => return,
                    },
                };
                if write_frame(&mut writer, &call).await.is_err() {
                    return;
                }
            }
        });
        let (answers, alive) = (waiting.clone(), open.clone());
        let (switch, stopped) = (self.switch.clone(), self.helper_stopped.clone());
        let leash = self.leash.clone();
        pumps.spawn(async move {
            while let Ok(Some(message)) = read_frame::<_, ControlMessage>(&mut reader).await {
                match message {
                    ControlMessage::Answer { id, result } => {
                        if id == STOP_CALL {
                            leash.confirm();
                        }
                        if let Some(tell) = lock(&answers).remove(&id) {
                            let _gone = tell.send(result);
                        }
                    }
                    ControlMessage::Stopped { reason } => {
                        leash.confirm();
                        stopped.store(true, Ordering::SeqCst);
                        if !switch.engaged() {
                            switch.engage(&reason);
                        }
                    }
                }
            }
            alive.store(false, Ordering::SeqCst);
            lock(&answers).clear();
        });
        let hello = ControlCall::Hello {
            protocol: CONTROL_PROTOCOL,
        };
        let greeting = match self.ask(&out, &waiting, hello, GREETING_LIMIT).await? {
            ControlReply::Hello(greeting) => greeting,
            _ => return Err(unexpected()),
        };
        if greeting.protocol != CONTROL_PROTOCOL || greeting.isolation.is_none() {
            return Err(HarnessError::unsupported(
                "desktop control, because its helper is not cut off from the network",
            ));
        }
        self.leash.hold(child);
        Ok(Arc::new(Link {
            out,
            waiting,
            open,
            greeting,
            _pumps: pumps,
        }))
    }

    async fn link(&self) -> HarnessResult<Arc<Link>> {
        let mut current = self.link.lock().await;
        if let Some(link) = current.as_ref() {
            if link.open.load(Ordering::SeqCst) {
                return Ok(link.clone());
            }
            current.take();
            lock(&self.restarts).ended(Instant::now());
        }
        if let Some(left) = lock(&self.restarts).wait(Instant::now()) {
            return Err(HarnessError::backend(
                "control helper",
                format!("it ended and starts again in {} ms", left.as_millis()),
                true,
            ));
        }
        self.helper_stopped
            .store(self.switch.engaged(), Ordering::SeqCst);
        let link = self.open().await.inspect_err(|_| {
            lock(&self.restarts).ended(Instant::now());
        })?;
        lock(&self.restarts).started(Instant::now());
        *current = Some(link.clone());
        Ok(link)
    }

    async fn call(&self, call: ControlCall, limit: Duration) -> HarnessResult<ControlReply> {
        let link = self.link().await?;
        if self.helper_stopped.load(Ordering::SeqCst) && !self.switch.engaged() {
            self.helper_stopped.store(false, Ordering::SeqCst);
            self.ask(&link.out, &link.waiting, ControlCall::Reset, LOOK_LIMIT)
                .await?;
        }
        self.ask(&link.out, &link.waiting, call, limit).await
    }

    /// What the running helper said about itself.
    pub async fn greeting(&self) -> HarnessResult<Greeting> {
        Ok(self.link().await?.greeting.clone())
    }

    /// The state of the helper, which is started for this if necessary.
    pub async fn status(&self) -> HarnessResult<ControlStatus> {
        match self.call(ControlCall::Status, LOOK_LIMIT).await? {
            ControlReply::Status(status) => Ok(status),
            _ => Err(unexpected()),
        }
    }

    /// Whether a helper is running now.
    pub async fn is_running(&self) -> bool {
        self.link
            .lock()
            .await
            .as_ref()
            .is_some_and(|link| link.open.load(Ordering::SeqCst))
    }
}

impl ControlPort for ControlClient {
    fn observe<'a>(
        &'a self,
        query: ObserveQuery,
    ) -> BoxFuture<'a, HarnessResult<ControlObservation>> {
        Box::pin(async move {
            match self.call(ControlCall::Observe(query), LOOK_LIMIT).await? {
                ControlReply::Observed(seen) => Ok(seen),
                _ => Err(unexpected()),
            }
        })
    }

    fn step<'a>(&'a self, step: ControlStep) -> BoxFuture<'a, HarnessResult<StepOutcome>> {
        Box::pin(async move {
            if self.switch.engaged() {
                return Err(HarnessError::denied("kill_switch", "kill switch engaged"));
            }
            let _shown = self.switch.activity().begin(Doing::Control);
            match self
                .call(ControlCall::Step(Box::new(step)), STEP_LIMIT)
                .await?
            {
                ControlReply::Stepped(outcome) => Ok(outcome),
                _ => Err(unexpected()),
            }
        })
    }

    fn capture<'a>(&'a self, query: CaptureQuery) -> BoxFuture<'a, HarnessResult<CapturedPicture>> {
        Box::pin(async move {
            let _shown = self.switch.activity().begin(Doing::Capture);
            match self.call(ControlCall::Capture(query), LOOK_LIMIT).await? {
                ControlReply::Captured(picture) => Ok(*picture),
                _ => Err(unexpected()),
            }
        })
    }

    fn outline<'a>(&'a self) -> BoxFuture<'a, HarnessResult<ScreenOutline>> {
        Box::pin(async move {
            let _shown = self.switch.activity().begin(Doing::Capture);
            match self.call(ControlCall::Outline, LOOK_LIMIT).await? {
                ControlReply::Outlined(outline) => Ok(*outline),
                _ => Err(unexpected()),
            }
        })
    }

    fn point_out<'a>(&'a self, places: Vec<LogicalPoint>) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move {
            match self
                .call(ControlCall::PointOut { places }, LOOK_LIMIT)
                .await?
            {
                ControlReply::Done => Ok(()),
                _ => Err(unexpected()),
            }
        })
    }
}
