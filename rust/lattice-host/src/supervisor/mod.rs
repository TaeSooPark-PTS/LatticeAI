mod chain_audit;
pub mod command;
pub mod health;
mod lazy;
mod monitor;
pub mod port;
pub mod process;
pub mod proxy;
pub mod role_handlers;
pub mod roles;
pub mod status;
pub mod token;
mod usage;
pub mod worker_env;

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{oneshot, watch, Mutex as AsyncMutex};
use tokio::task::JoinHandle;

use lattice_sys::backoff::BackoffPolicy;

pub use command::{
    resolve_worker_command, CommandOrigin, EnvOverlayProbe, HostProbe, ResolveError, StaticProbe,
    SystemProbe, WorkerCommand,
};
pub use health::{
    check_health, http_client, probe_health, proxy_client, wait_for_health, HealthReport,
    HealthTimeout,
};
pub use port::{
    find_free_port, is_port_free, preferred_port, PortError, DEFAULT_PORT, DEFAULT_SCAN_ATTEMPTS,
};
pub use process::SignalOutcome;
pub use status::{origin_for, WorkerStatus};
pub use token::{WorkerToken, WORKER_HOST_PID_ENV, WORKER_PORT_ENV, WORKER_TOKEN_ENV};
pub use worker_env::{
    cors_allowed_origins, csrf_trusted_origins, worker_env, CORS_ALLOWED_ORIGINS_ENV,
    CSRF_TRUSTED_ORIGINS_ENV,
};

use monitor::{run_health_poller, run_monitor, Shared};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum WorkerMode {
    #[default]
    Auto,
    Required,
    Disabled,
}

impl WorkerMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Required => "required",
            Self::Disabled => "disabled",
        }
    }

    fn from_probe(probe: &dyn HostProbe) -> Option<Self> {
        match probe
            .env_var("LATTICEAI_WORKER_MODE")?
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "auto" => Some(Self::Auto),
            "required" => Some(Self::Required),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub port: u16,
    pub gateway_port: Option<u16>,
    pub supervise: bool,
    pub worker_mode: WorkerMode,
    pub runtime_dir: Option<PathBuf>,
    pub log_dir: Option<PathBuf>,
    pub health_interval: Duration,
    pub health_deadline: Duration,
    pub health_poll_interval: Duration,
    pub backoff: BackoffPolicy,
    pub stop_grace: Duration,
    /// Rest time of a worker started on demand, in place of the one of the power state.
    pub worker_idle: Option<Duration>,
    pub extra_env: Vec<(String, String)>,
    pub worker_token: Option<WorkerToken>,
}

impl SupervisorConfig {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            gateway_port: None,
            supervise: true,
            worker_mode: WorkerMode::Auto,
            runtime_dir: None,
            log_dir: None,
            health_interval: Duration::from_millis(250),
            health_deadline: Duration::from_secs(45),
            health_poll_interval: Duration::from_secs(30),
            backoff: BackoffPolicy::default(),
            stop_grace: Duration::from_secs(5),
            worker_idle: None,
            extra_env: Vec::new(),
            worker_token: WorkerToken::generate().ok(),
        }
    }

    pub fn with_worker_token(mut self, token: WorkerToken) -> Self {
        self.worker_token = Some(token);
        self
    }

    pub fn with_worker_mode(mut self, mode: WorkerMode) -> Self {
        self.worker_mode = mode;
        self
    }

    pub fn with_system_dirs(mut self, probe: &dyn HostProbe) -> Self {
        self.log_dir = worker_env::ltcai_home(probe);
        self.runtime_dir = worker_env::desktop_runtime_dir(probe);
        self.inherit_agent_root(probe);
        if let Ok(token) = WorkerToken::resolve(probe) {
            self.worker_token = Some(token);
        }
        self
    }

    fn inherit_agent_root(&mut self, probe: &dyn HostProbe) {
        if self
            .extra_env
            .iter()
            .any(|(key, _)| key == worker_env::AGENT_ROOT_ENV)
        {
            return;
        }
        if let Some(root) = probe.env_var(worker_env::AGENT_ROOT_ENV) {
            let trimmed = root.trim();
            if !trimmed.is_empty() {
                self.extra_env
                    .push((worker_env::AGENT_ROOT_ENV.into(), trimmed.to_string()));
            }
        }
    }

    pub fn agent_root(&self) -> Option<PathBuf> {
        if let Some((_, value)) = self
            .extra_env
            .iter()
            .rev()
            .find(|(key, _)| key == worker_env::AGENT_ROOT_ENV)
        {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed));
            }
        }
        self.runtime_dir
            .as_ref()
            .map(|dir| dir.join("agent_workspace"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorError {
    Resolve(ResolveError),
    Spawn(String),
    Health(String),
    Stopped(String),
    Client(String),
}

impl fmt::Display for SupervisorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SupervisorError::Resolve(err) => write!(f, "{err}"),
            SupervisorError::Spawn(message)
            | SupervisorError::Health(message)
            | SupervisorError::Stopped(message)
            | SupervisorError::Client(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SupervisorError {}

#[derive(Default)]
struct Tasks {
    monitor: Option<JoinHandle<()>>,
    health: Option<JoinHandle<()>>,
    lazy: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct Supervisor {
    shared: Arc<Shared>,
    stop_tx: watch::Sender<bool>,
    /// Ends the current worker alone; `stop_tx` ends the endpoint in front of it too.
    rest_tx: watch::Sender<bool>,
    usage: usage::Usage,
    tasks: Arc<AsyncMutex<Tasks>>,
    boot: Arc<AsyncMutex<()>>,
}

impl Supervisor {
    pub fn new(config: SupervisorConfig) -> Result<Self, SupervisorError> {
        Self::with_probe(config, Arc::new(SystemProbe))
    }

    pub fn with_probe(
        mut config: SupervisorConfig,
        probe: Arc<dyn HostProbe>,
    ) -> Result<Self, SupervisorError> {
        if config.worker_mode == WorkerMode::Auto {
            config.worker_mode = WorkerMode::from_probe(probe.as_ref()).unwrap_or(WorkerMode::Auto);
        }
        let deferred = config.worker_mode == WorkerMode::Auto
            && config.supervise
            && lazy::providers_are_native(probe.as_ref());
        let process_port = if deferred {
            find_free_port(
                config.port.checked_add(1).unwrap_or(DEFAULT_PORT),
                DEFAULT_SCAN_ATTEMPTS,
                &[config.port, config.gateway_port.unwrap_or(0)],
            )
            .map_err(|error| SupervisorError::Spawn(error.to_string()))?
        } else {
            config.port
        };
        let client = http_client().map_err(|err| SupervisorError::Client(err.to_string()))?;
        Ok(Self {
            shared: Arc::new(Shared::with_mode(
                config,
                probe,
                client,
                process_port,
                deferred,
            )),
            stop_tx: watch::channel(false).0,
            rest_tx: watch::channel(false).0,
            usage: usage::Usage::default(),
            tasks: Arc::new(AsyncMutex::new(Tasks::default())),
            boot: Arc::new(AsyncMutex::new(())),
        })
    }

    pub fn worker_mode(&self) -> WorkerMode {
        self.shared.config.worker_mode
    }

    pub fn port(&self) -> u16 {
        self.shared.config.port
    }

    pub fn worker_token(&self) -> Option<WorkerToken> {
        self.shared.config.worker_token.clone()
    }

    pub fn worker_origin(&self) -> String {
        origin_for(self.port())
    }

    pub fn client(&self) -> lattice_egress::Client {
        self.shared.client.clone()
    }

    pub fn status(&self) -> WorkerStatus {
        self.shared.snapshot()
    }

    pub async fn probe_health(&self) -> bool {
        if self.shared.config.worker_mode == WorkerMode::Disabled
            || (self.shared.deferred && !self.status().running)
        {
            return false;
        }
        let healthy = check_health(&self.shared.client, &self.shared.origin()).await;
        self.shared.observe_health(healthy);
        self.shared.snapshot().healthy
    }

    pub async fn start(&self) -> Result<WorkerStatus, SupervisorError> {
        let _boot = self.boot.lock().await;
        self.stop_tx.send_replace(false);
        if self.shared.config.worker_mode == WorkerMode::Disabled {
            self.shared.state().started = true;
            return Ok(self.status());
        }
        if self.shared.deferred {
            let mut tasks = self.tasks.lock().await;
            if tasks.lazy.is_none() {
                tasks.lazy = Some(lazy::serve(self.clone()).await?);
            }
            self.shared.state().started = true;
            return Ok(self.status());
        }
        if self.shared.state().started {
            return Ok(self.status());
        }
        self.shared.state().started = true;
        self.start_worker().await
    }

    pub async fn ensure_worker(&self) -> Result<WorkerStatus, SupervisorError> {
        let _boot = self.boot.lock().await;
        if self.shared.config.worker_mode == WorkerMode::Disabled {
            return Err(SupervisorError::Stopped("worker mode is disabled".into()));
        }
        if !self.shared.state().started || *self.stop_tx.borrow() {
            return Err(SupervisorError::Stopped("supervisor is stopped".into()));
        }
        if self.status().healthy {
            return Ok(self.status());
        }
        {
            let tasks = self.tasks.lock().await;
            if tasks
                .monitor
                .as_ref()
                .is_some_and(|task| !task.is_finished())
                || tasks
                    .health
                    .as_ref()
                    .is_some_and(|task| !task.is_finished())
                    && !self.shared.config.supervise
            {
                return Err(SupervisorError::Health("worker is recovering".into()));
            }
        }
        self.start_worker().await
    }

    async fn start_worker(&self) -> Result<WorkerStatus, SupervisorError> {
        self.shared.state().last_error = None;
        self.rest_tx.send_replace(false);
        if *self.stop_tx.borrow() {
            return Err(SupervisorError::Stopped("supervisor is stopped".into()));
        }
        if !self.shared.config.supervise {
            let mut tasks = self.tasks.lock().await;
            tasks.health = Some(tokio::spawn(run_health_poller(
                Arc::clone(&self.shared),
                self.stop_tx.subscribe(),
            )));
            drop(tasks);
            self.probe_health().await;
            return Ok(self.shared.snapshot());
        }

        let (gate_tx, gate_rx) = oneshot::channel();
        {
            let mut tasks = self.tasks.lock().await;
            if let Some(task) = tasks.health.take() {
                task.abort();
            }
            tasks.monitor = Some(tokio::spawn(run_monitor(
                Arc::clone(&self.shared),
                self.rest_tx.subscribe(),
                gate_tx,
            )));
        }

        match gate_rx.await {
            Ok(Ok(())) => Ok(self.shared.snapshot()),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(SupervisorError::Stopped(
                "supervisor monitor ended before the worker came up".into(),
            )),
        }
    }

    /// Ends the worker process and waits for its monitor, so that the next start finds neither.
    async fn end_worker(&self) {
        self.rest_tx.send_replace(true);
        let pid = self.shared.state().pid;
        if let Some(pid) = pid {
            process::terminate(pid);
        }
        let deadline = Instant::now() + self.shared.config.stop_grace;
        while Instant::now() < deadline && self.shared.state().running {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        if self.shared.state().running {
            if let Some(pid) = pid {
                process::force_kill(pid);
            }
        }

        let monitor = self.tasks.lock().await.monitor.take();
        if let Some(mut handle) = monitor {
            let grace = self.shared.config.stop_grace + Duration::from_secs(1);
            if tokio::time::timeout(grace, &mut handle).await.is_err() {
                handle.abort();
            }
        }
        let mut state = self.shared.state();
        state.running = false;
        state.healthy = false;
        state.pid = None;
        state.started_at = None;
    }

    /// Ends a worker that nothing uses. One that still holds a model stays, because the next
    /// message would find the model gone.
    async fn rest_worker(&self) -> bool {
        let _boot = self.boot.lock().await;
        if !self.status().healthy || self.usage.quiet_for().is_none() {
            return false;
        }
        let report = probe_health(&self.shared.client, &self.shared.origin()).await;
        let holds_models = report
            .body
            .as_ref()
            .and_then(|body| body.get("loaded")?.as_array())
            .is_some_and(|loaded| !loaded.is_empty());
        if !report.healthy || holds_models || self.usage.quiet_for().is_none() {
            return false;
        }
        self.end_worker().await;
        self.shared.state().last_error = None;
        true
    }

    pub async fn stop(&self) -> WorkerStatus {
        self.stop_tx.send_replace(true);
        self.rest_tx.send_replace(true);
        let _boot = self.boot.lock().await;
        self.end_worker().await;
        let mut tasks = self.tasks.lock().await;
        if let Some(handle) = tasks.health.take() {
            handle.abort();
        }
        if let Some(handle) = tasks.lazy.take() {
            handle.abort();
            let _ = handle.await;
        }
        drop(tasks);

        self.shared.state().started = false;
        self.shared.snapshot()
    }

    pub async fn restart(&self) -> Result<WorkerStatus, SupervisorError> {
        self.stop().await;
        self.start().await
    }
}

impl fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Supervisor")
            .field("port", &self.shared.config.port)
            .field("supervised", &self.shared.config.supervise)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> SupervisorConfig {
        let mut config = SupervisorConfig::new(4825);
        config.health_deadline = Duration::from_millis(30);
        config.health_interval = Duration::from_millis(5);
        config.health_poll_interval = Duration::from_millis(20);
        config.stop_grace = Duration::from_millis(200);
        config
    }

    #[test]
    fn defaults_are_the_documented_ones() {
        let config = SupervisorConfig::new(DEFAULT_PORT);
        assert_eq!(config.port, 4825);
        assert!(config.supervise);
        assert_eq!(config.backoff.base, Duration::from_millis(500));
        assert_eq!(config.backoff.cap, Duration::from_secs(30));
    }

    #[test]
    fn system_dirs_come_from_home() {
        let dir = tempfile::tempdir().expect("tempdir");
        let probe = StaticProbe::new().with_env("HOME", &dir.path().to_string_lossy());
        let config = SupervisorConfig::new(4825).with_system_dirs(&probe);
        assert_eq!(config.log_dir, Some(dir.path().join(".ltcai")));
        assert_eq!(
            config.runtime_dir,
            Some(dir.path().join(".ltcai").join("desktop-runtime"))
        );
        assert_eq!(
            config.agent_root(),
            Some(
                dir.path()
                    .join(".ltcai")
                    .join("desktop-runtime")
                    .join("agent_workspace")
            ),
            "without LATTICEAI_AGENT_ROOT the desktop runtime is the fallback"
        );
    }

    #[test]
    fn an_explicit_agent_root_wins_over_the_desktop_runtime() {
        let dir = tempfile::tempdir().expect("tempdir");
        let probe = StaticProbe::new()
            .with_env("HOME", &dir.path().to_string_lossy())
            .with_env("LATTICEAI_AGENT_ROOT", "/tmp/session/agent");
        let config = SupervisorConfig::new(4825).with_system_dirs(&probe);
        assert_eq!(
            config.agent_root(),
            Some(PathBuf::from("/tmp/session/agent"))
        );
        assert!(
            config
                .extra_env
                .iter()
                .any(|(key, value)| key == "LATTICEAI_AGENT_ROOT" && value == "/tmp/session/agent"),
            "the worker must inherit the same root via extra_env: {:?}",
            config.extra_env
        );
    }

    #[tokio::test]
    async fn an_unresolvable_worker_fails_start_with_a_clear_error() {
        let supervisor =
            Supervisor::with_probe(config(), Arc::new(StaticProbe::new())).expect("supervisor");
        let err = supervisor.start().await.expect_err("nothing to run");
        assert!(matches!(err, SupervisorError::Resolve(_)));
        let status = supervisor.status();
        assert!(!status.running);
        assert!(status
            .last_error
            .unwrap_or_default()
            .contains("latticeai.worker_app"));
        supervisor.stop().await;
    }

    #[tokio::test]
    async fn unsupervised_mode_never_spawns_anything() {
        let mut config = config();
        config.supervise = false;
        config.port = 1;
        let supervisor =
            Supervisor::with_probe(config, Arc::new(StaticProbe::new())).expect("supervisor");
        let status = supervisor.start().await.expect("no spawn, no failure");
        assert!(!status.supervised);
        assert!(!status.healthy);
        assert_eq!(status.pid, None);
        assert_eq!(supervisor.worker_origin(), "http://127.0.0.1:1");
        supervisor.stop().await;
    }

    #[tokio::test]
    async fn start_is_idempotent() {
        let mut config = config();
        config.supervise = false;
        let supervisor =
            Supervisor::with_probe(config, Arc::new(StaticProbe::new())).expect("supervisor");
        supervisor.start().await.expect("first start");
        supervisor.start().await.expect("second start is a no-op");
        supervisor.stop().await;
    }

    #[test]
    fn debug_does_not_leak_internals() {
        let supervisor = Supervisor::new(config()).expect("supervisor");
        let rendered = format!("{supervisor:?}");
        assert!(rendered.contains("port: 4825"));
        assert!(rendered.contains("supervised: true"));
    }

    #[test]
    fn errors_render_their_message() {
        assert_eq!(
            SupervisorError::Spawn("boom".into()).to_string(),
            "boom".to_string()
        );
        assert!(SupervisorError::Resolve(ResolveError::NotFound)
            .to_string()
            .contains("worker unavailable"));
    }

    #[tokio::test]
    async fn supervisor_has_no_idle_auto_shutdown_and_stays_explicit_on_off() {
        let mut config = config();
        config.supervise = false;
        let supervisor =
            Supervisor::with_probe(config, Arc::new(StaticProbe::new())).expect("supervisor");
        supervisor.start().await.expect("start");
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(supervisor.shared.state().started);
        let stopped = supervisor.stop().await;
        assert!(!supervisor.shared.state().started);
        assert!(!stopped.ready);
        assert!(!stopped.running);
    }
}
