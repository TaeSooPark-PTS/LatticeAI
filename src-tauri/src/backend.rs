use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_control_core::kill_switch::AtomicKillSwitch;
use lattice_host::gateway::discovery::{self, Publication};
use lattice_host::gateway::vault::gate;
use lattice_host::gateway::{bind_loopback, mounts, serve_gateway, GatewayState};
use lattice_host::supervisor::{
    proxy_client, EnvOverlayProbe, HostProbe, Supervisor, SupervisorConfig, SystemProbe,
    WorkerMode, WorkerStatus,
};

use serde::Serialize;

use crate::topology::{self, Plan, PortPolicy, Topology};

const WORKER_MODULE: &str = "latticeai.worker_app";
const BACKEND_CMD_ENV: &str = "LATTICEAI_DESKTOP_BACKEND_CMD";

#[derive(Debug, Clone, Serialize)]
pub struct BackendStatus {
    pub origin: String,
    pub command: String,
    pub cwd: Option<String>,
    pub running: bool,
    pub pid: Option<u32>,
    pub last_error: Option<String>,
    pub healthy: bool,
    pub port: u16,
    pub supervised: bool,
    pub restarts: u32,
    pub uptime_seconds: Option<u64>,
    pub topology: String,
    pub worker_origin: String,
    pub gateway_origin: Option<String>,
    pub jobs_running: bool,
    pub gateway_error: Option<String>,
    pub worker_warning: Option<String>,
}

struct RunningGateway {
    shutdown: tokio::sync::oneshot::Sender<()>,
    jobs_shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    task: tauri::async_runtime::JoinHandle<()>,
    _publication: Option<Publication>,
}

type OnSwitch = Box<dyn Fn(&AtomicKillSwitch) + Send + Sync>;

/// The switch of the gateway that runs in this process, and who wants to know of a new one.
#[derive(Default)]
struct SwitchInUse {
    switch: Option<AtomicKillSwitch>,
    hook: Option<OnSwitch>,
}

pub struct DesktopBackend {
    plan: Plan,
    port_policy: PortPolicy,
    supervisor: Supervisor,
    health_deadline: Duration,
    gateway_lifecycle: tokio::sync::Mutex<()>,
    restart_lock: tokio::sync::Mutex<()>,
    gateway: Mutex<Option<RunningGateway>>,
    jobs: Mutex<Option<Arc<lattice_ingest::jobs::Scheduler>>>,
    gateway_error: Mutex<Option<String>>,
    access_token: Mutex<Option<String>>,
    discovery: Option<std::path::PathBuf>,
    switch: Mutex<SwitchInUse>,
    on_wait: Mutex<Option<WaitHook>>,
    leaving: tokio::sync::watch::Sender<bool>,
}

type WaitHook = Box<dyn FnOnce() + Send>;

fn discovery_file(probe: &dyn HostProbe) -> Option<std::path::PathBuf> {
    if let Some(explicit) = probe
        .env_var(discovery::DISCOVERY_ENV)
        .filter(|value| !value.is_empty())
    {
        return Some(explicit.into());
    }
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|key| probe.env_var(key))
        .find(|home| !home.is_empty())
        .map(|home| {
            std::path::PathBuf::from(home)
                .join(".ltcai")
                .join(discovery::DISCOVERY_FILE)
        })
}

fn bundled_worker_present(probe: &dyn HostProbe) -> bool {
    let Some(resources) = probe.resource_dir() else {
        return false;
    };
    for root in [resources.join("_up_"), resources] {
        if probe.is_file(&root.join("latticeai").join("worker_app.py"))
            || probe.is_file(&root.join("latticeai").join("cli").join("entrypoint.py"))
        {
            return true;
        }
    }
    false
}

pub fn resolve_packaged_host_binary(
    probe: &dyn HostProbe,
    exe_dir: Option<&std::path::Path>,
    workspace_root: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    let bin_name = if cfg!(windows) {
        "lattice-host.exe"
    } else {
        "lattice-host"
    };
    for env_key in ["LATTICEAI_HOST_BIN", "LTCAI_HOST"] {
        if let Some(pinned) = probe.env_var(env_key).filter(|v| !v.trim().is_empty()) {
            let path = std::path::PathBuf::from(pinned);
            if probe.is_file(&path) {
                return Some(path);
            }
        }
    }
    if let Some(dir) = exe_dir {
        let sidecar_arch = format!(
            "lattice-host-{}-{}{}",
            std::env::consts::ARCH,
            std::env::consts::OS,
            if cfg!(windows) { ".exe" } else { "" }
        );
        for candidate in [dir.join(bin_name), dir.join(sidecar_arch)] {
            if probe.is_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Some(resources) = probe.resource_dir() {
        for candidate in [
            resources.join("bin").join(bin_name),
            resources.join(bin_name),
        ] {
            if probe.is_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = probe
        .env_var("HOME")
        .or_else(|| probe.env_var("USERPROFILE"))
        .filter(|v| !v.trim().is_empty())
    {
        let managed = std::path::PathBuf::from(home)
            .join(".ltcai")
            .join("bin")
            .join(bin_name);
        if probe.is_file(&managed) {
            return Some(managed);
        }
    }
    if let Some(ws) = workspace_root {
        for profile in ["release", "debug"] {
            let built = ws.join("rust").join("target").join(profile).join(bin_name);
            if probe.is_file(&built) {
                return Some(built);
            }
        }
    }
    None
}

fn resolve_worker_python(probe: &dyn HostProbe) -> Option<String> {
    if probe
        .env_var(BACKEND_CMD_ENV)
        .filter(|value| !value.trim().is_empty())
        .is_some()
    {
        return None;
    }
    for env_key in ["LATTICEAI_WORKER_PYTHON", "LTCAI_PYTHON"] {
        if let Some(pinned) = probe.env_var(env_key).filter(|v| !v.trim().is_empty()) {
            return Some(pinned);
        }
    }
    let candidates = lattice_host::supervisor::command::python_candidates(probe);
    if bundled_worker_present(probe) {
        return candidates
            .iter()
            .find(|program| probe.module_importable(program, "uvicorn"))
            .or_else(|| {
                candidates
                    .iter()
                    .find(|program| probe.is_file(std::path::Path::new(program)))
            })
            .cloned();
    }
    candidates
        .iter()
        .find(|program| probe.module_importable(program, WORKER_MODULE))
        .cloned()
        .or_else(|| candidates.first().cloned())
}

fn resolve_launch_env_overrides(probe: &dyn HostProbe) -> Vec<(String, String)> {
    let mut overrides = Vec::new();
    if probe
        .env_var("LTCAI_PYTHON")
        .filter(|v| !v.trim().is_empty())
        .is_none()
    {
        if let Some(python) = resolve_worker_python(probe) {
            overrides.push(("LTCAI_PYTHON".to_string(), python));
        }
    }
    if probe
        .env_var("LATTICEAI_HOST_BIN")
        .filter(|v| !v.trim().is_empty())
        .is_none()
    {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        let workspace_root = std::env::current_dir().ok();
        if let Some(host_bin) =
            resolve_packaged_host_binary(probe, exe_dir.as_deref(), workspace_root.as_deref())
        {
            overrides.push((
                "LATTICEAI_HOST_BIN".to_string(),
                host_bin.to_string_lossy().into_owned(),
            ));
        }
    }
    overrides
}

impl DesktopBackend {
    pub fn resolve() -> Result<Self, String> {
        let overrides = resolve_launch_env_overrides(&SystemProbe);
        let probe: Arc<dyn HostProbe> = if overrides.is_empty() {
            Arc::new(SystemProbe)
        } else {
            Arc::new(EnvOverlayProbe::new(
                Arc::new(SystemProbe),
                overrides.clone(),
            ))
        };
        Self::with_probe_policy_and_env(probe, PortPolicy::for_build(), overrides)
    }

    #[cfg(test)]
    pub fn with_probe(probe: Arc<dyn HostProbe>) -> Result<Self, String> {
        Self::with_probe_policy_and_env(probe, PortPolicy::AllowDynamicFallback, Vec::new())
    }

    #[cfg(test)]
    pub fn with_probe_and_policy(
        probe: Arc<dyn HostProbe>,
        port_policy: PortPolicy,
    ) -> Result<Self, String> {
        Self::with_probe_policy_and_env(probe, port_policy, Vec::new())
    }

    fn with_probe_policy_and_env(
        probe: Arc<dyn HostProbe>,
        port_policy: PortPolicy,
        extra_env: Vec<(String, String)>,
    ) -> Result<Self, String> {
        let plan = topology::resolve_with_policy(&*probe, port_policy)?;
        let mut config = SupervisorConfig::new(plan.worker_port)
            .with_system_dirs(&*probe)
            .with_worker_mode(WorkerMode::Auto);
        config.supervise = plan.supervised();
        config.gateway_port = plan.gateway_port;
        config.extra_env.extend(extra_env);
        let health_deadline = config.health_deadline;
        let supervisor =
            Supervisor::with_probe(config, Arc::clone(&probe)).map_err(|err| err.to_string())?;
        let jobs = (plan.topology == Topology::Gateway)
            .then(|| mounts::scheduler(&plan.worker_origin, supervisor.client()));
        Ok(Self {
            plan,
            port_policy,
            supervisor,
            health_deadline,
            gateway_lifecycle: tokio::sync::Mutex::new(()),
            restart_lock: tokio::sync::Mutex::new(()),
            gateway: Mutex::new(None),
            jobs: Mutex::new(jobs),
            gateway_error: Mutex::new(None),
            access_token: Mutex::new(None),
            discovery: discovery_file(&*probe),
            switch: Mutex::default(),
            on_wait: Mutex::new(None),
            leaving: tokio::sync::watch::Sender::new(false),
        })
    }

    pub fn origin(&self) -> &str {
        &self.plan.origin
    }

    pub fn app_url(&self) -> String {
        let url = self.plan.app_url();
        match self.access_token() {
            Some(token) => format!(
                "{url}?{}={token}&{}=1",
                lattice_auth::install_token::LOCAL_TOKEN_QUERY,
                lattice_auth::install_token::LOCAL_WINDOW_QUERY
            ),
            None => url,
        }
    }

    pub fn access_token(&self) -> Option<String> {
        if let Some(token) = self
            .access_token
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            return Some(token);
        }
        if self.plan.topology != Topology::External {
            return None;
        }
        let port = topology::origin_port(&self.plan.origin)?;
        self.discovery
            .as_deref()
            .and_then(discovery::read)
            .filter(|record| record.port == port)
            .and_then(|record| record.token)
    }

    /// Calls `hook` with the switch that stops all work on the screen, now and after each restart.
    pub fn on_switch(&self, hook: impl Fn(&AtomicKillSwitch) + Send + Sync + 'static) {
        let mut used = self.switch.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(switch) = &used.switch {
            hook(switch);
        }
        used.hook = Some(Box::new(hook));
    }

    fn use_switch(&self, switch: &AtomicKillSwitch) {
        let mut used = self.switch.lock().unwrap_or_else(|e| e.into_inner());
        used.switch = Some(switch.clone());
        if let Some(hook) = &used.hook {
            hook(switch);
        }
    }

    pub fn supervised(&self) -> bool {
        self.plan.supervised()
    }

    pub fn topology(&self) -> Topology {
        self.plan.topology
    }

    pub fn gateway_error(&self) -> Option<String> {
        self.gateway_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(test)]
    pub async fn start(&self) -> BackendStatus {
        if self.prepare_gateway().await {
            self.start_worker().await;
        }
        self.status().await
    }

    /// Runs `hook` once when the data folder needs a person before the app can start.
    pub fn when_waiting(&self, hook: impl FnOnce() + Send + 'static) {
        *self.on_wait.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(hook));
    }

    /// Waits at the door of an encrypted data folder. Returns nothing when the app is closing.
    async fn open_data_folder(
        &self,
        listener: tokio::net::TcpListener,
    ) -> Result<Option<tokio::net::TcpListener>, String> {
        let hook = self
            .on_wait
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let mut leaving = self.leaving.subscribe();
        let (listener, passed) = gate::pass_from_env(
            listener,
            std::net::Ipv4Addr::LOCALHOST.into(),
            || {
                if let Some(hook) = hook {
                    hook();
                }
            },
            async move {
                if leaving.wait_for(|leaving| *leaving).await.is_err() {
                    std::future::pending::<()>().await;
                }
            },
        )
        .await
        .map_err(|error| error.to_string())?;
        Ok((passed == gate::Passed::Open).then_some(listener))
    }

    pub async fn prepare_gateway(&self) -> bool {
        self.start_gateway().await;
        if let Some(reason) = self.gateway_error() {
            tracing::info!("staying on the bundled shell — {reason}");
            return false;
        }
        if self.plan.supervised() {
            return true;
        }
        self.wait_until_serving().await
    }

    pub async fn start_worker(&self) {
        if !self.plan.supervised() {
            return;
        }
        let outcome = self.supervisor.start().await;
        if let Err(err) = &outcome {
            tracing::warn!("worker did not come up: {err}");
        }
    }

    async fn start_gateway(&self) {
        let Some(port) = self.plan.gateway_port else {
            return;
        };
        let _lifecycle = self.gateway_lifecycle.lock().await;
        if self
            .gateway
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
        {
            return;
        }
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        let listener = match bind_loopback(addr).await {
            Ok(listener) => listener,
            Err(err) => {
                let message = match self.port_policy {
                    PortPolicy::PinnedProduction => format!(
                        "the gateway could not bind {addr}: {err} — production Lattice AI \
                         pins http://127.0.0.1:{port} to match desktop CSP and IPC capabilities \
                         and will not silently fall back to an unreachable port. Free port \
                         {port} or set LATTICEAI_DESKTOP_BACKEND_ORIGIN=http://127.0.0.1:{port} \
                         to attach to an already-running lattice-host"
                    ),
                    PortPolicy::AllowDynamicFallback => format!(
                        "the gateway could not bind {addr}: {err} — \
                         set LATTICEAI_PORT to a free port, or \
                         LATTICEAI_DESKTOP_BACKEND_ORIGIN to an already-running lattice-host"
                    ),
                };
                tracing::warn!("{message}");
                *self.gateway_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
                return;
            }
        };

        let listener = match self.open_data_folder(listener).await {
            Ok(Some(listener)) => listener,
            Ok(None) => {
                *self.gateway_error.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some("the app closed before the data folder was opened".into());
                return;
            }
            Err(message) => {
                tracing::error!("{message}");
                *self.gateway_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
                return;
            }
        };

        if let Some(Err(err)) = lattice_host::supervisor::roles::bootstrap_socket_dir_from_env() {
            tracing::warn!("the harness socket directory could not be prepared: {err}");
        }
        if let Err(err) = lattice_host::egress::start() {
            let message = format!("the outbound proxy could not start: {err}");
            tracing::warn!("{message}");
            *self.gateway_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
            return;
        }
        let mut state = match GatewayState::with_client(
            Arc::new(self.supervisor.clone()),
            self.supervisor.client(),
        ) {
            Ok(state) => state,
            Err(err) => {
                let message = format!("the gateway could not initialize HTTP client: {err}");
                tracing::warn!("{message}");
                *self.gateway_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
                return;
            }
        };
        if let Some(root) = self.agent_root() {
            state = state.with_agent_root(root);
        }
        let mut state = match state.open_product() {
            Ok(state) => state,
            Err(err) => {
                let message = format!("the gateway could not open the product surface: {err}");
                tracing::warn!("{message}");
                *self.gateway_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
                return;
            }
        };
        state = self.attach_product_scheduler(state);
        if let Some(product) = state.product() {
            self.use_switch(product.pointer.kill_switch());
        }
        let auth = state.product().map(|product| Arc::clone(&product.auth));
        let token = auth
            .as_deref()
            .filter(|auth| auth.local_token_policy() == lattice_auth::LocalTokenPolicy::Required)
            .and_then(|auth| auth.ensure_install_token().ok())
            .map(|token| token.expose().to_string());
        let publication = self.discovery.clone().and_then(|path| {
            let record = discovery::HostDiscovery::for_bound(addr, auth.as_deref());
            Publication::publish(path, &record)
                .map_err(|err| {
                    tracing::warn!("could not publish host discovery: {err}");
                })
                .ok()
        });

        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let task = tauri::async_runtime::spawn(async move {
            if let Err(err) = serve_gateway(listener, Arc::new(state), async {
                let _ = rx.await;
            })
            .await
            {
                tracing::warn!("the gateway stopped: {err}");
            }
        });
        *self.gateway_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.access_token.lock().unwrap_or_else(|e| e.into_inner()) = token;
        *self.gateway.lock().unwrap_or_else(|e| e.into_inner()) = Some(RunningGateway {
            shutdown: tx,
            jobs_shutdown: self.start_jobs(),
            task,
            _publication: publication,
        });
        tracing::info!("gateway listening on {}", self.origin());
    }

    fn attach_product_scheduler(&self, mut state: GatewayState) -> GatewayState {
        if self.plan.topology == Topology::Gateway {
            if let Some(product) = state.product() {
                let scheduler = mounts::scheduler_for_product(
                    &self.plan.worker_origin,
                    self.supervisor.client(),
                    product,
                );
                state = state.with_jobs(Arc::clone(&scheduler));
                *self.jobs.lock().unwrap_or_else(|e| e.into_inner()) = Some(scheduler);
                return state;
            }
        }
        if let Some(scheduler) = self.jobs.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            state = state.with_jobs(scheduler);
        }
        state
    }

    fn start_jobs(&self) -> Option<tokio::sync::oneshot::Sender<()>> {
        let scheduler = self
            .jobs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()?;
        if !mounts::jobs_enabled_from_env() {
            tracing::info!("jobs scheduler off (LATTICEAI_JOBS); /host/jobs is manual only");
            return None;
        }
        let interval = scheduler.config().interval.as_secs();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        scheduler.spawn(async move {
            let _ = receiver.await;
        });
        tracing::info!("jobs scheduler every {interval}s");
        Some(sender)
    }

    fn agent_root(&self) -> Option<std::path::PathBuf> {
        SupervisorConfig::new(self.plan.worker_port)
            .with_system_dirs(&SystemProbe)
            .agent_root()
    }

    async fn wait_until_serving(&self) -> bool {
        let Ok(client) = proxy_client() else {
            return false;
        };
        let url = format!("{}/host/health", self.origin().trim_end_matches('/'));
        tokio::time::timeout(self.health_deadline, async {
            loop {
                let response = client
                    .get(&url)
                    .timeout(Duration::from_secs(3))
                    .send()
                    .await;
                let served =
                    response.and_then(|response| response.error_for_status().map_err(Into::into));
                if let Ok(response) = served {
                    if response
                        .json::<serde_json::Value>()
                        .await
                        .is_ok_and(|body| body["host"] == "ok")
                    {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .is_ok()
    }

    pub async fn status(&self) -> BackendStatus {
        let healthy = self.supervisor.probe_health().await;
        let mut status = self.snapshot();
        status.healthy = healthy;
        status
    }

    pub async fn stop(&self) -> BackendStatus {
        let status = self.supervisor.stop().await;
        self.render(&status)
    }

    pub async fn restart(&self) -> Result<BackendStatus, String> {
        if !self.supervised() {
            return Err("The backend is managed by another process.".into());
        }
        let _restart = self.restart_lock.lock().await;
        self.stop_gateway().await;
        self.stop().await;
        self.start_gateway().await;
        if let Some(reason) = self.gateway_error() {
            return Err(reason);
        }
        self.supervisor
            .start()
            .await
            .map_err(|error| error.to_string())?;
        Ok(self.status().await)
    }

    pub async fn stop_gateway(&self) {
        self.leaving.send_replace(true);
        let _lifecycle = self.gateway_lifecycle.lock().await;
        self.leaving.send_replace(false);
        let running = {
            let mut guard = self.gateway.lock().unwrap_or_else(|e| e.into_inner());
            guard.take()
        };
        if let Some(mut gw) = running {
            if let Some(stop) = gw.jobs_shutdown.take() {
                let _ = stop.send(());
            }
            let _ = gw.shutdown.send(());
            if tokio::time::timeout(Duration::from_secs(5), &mut gw.task)
                .await
                .is_err()
            {
                gw.task.abort();
                let _ = gw.task.await;
            }
        }
    }

    fn snapshot(&self) -> BackendStatus {
        self.render(&self.supervisor.status())
    }

    fn render(&self, status: &WorkerStatus) -> BackendStatus {
        BackendStatus {
            origin: self.plan.origin.clone(),
            command: self.command_text(status),
            cwd: status.cwd.clone(),
            running: status.running,
            pid: status.pid,
            last_error: status.last_error.clone(),
            healthy: status.healthy,
            port: status.port,
            supervised: status.supervised,
            restarts: status.restarts,
            uptime_seconds: status.uptime_seconds,
            topology: self.plan.topology.as_str().to_string(),
            worker_origin: self.plan.worker_origin.clone(),
            gateway_origin: self.plan.gateway_port.map(|_| self.plan.origin.clone()),
            jobs_running: self
                .jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|scheduler| scheduler.is_running())
                .unwrap_or(false),
            gateway_error: self.gateway_error(),
            worker_warning: self.worker_warning(status),
        }
    }

    fn worker_warning(&self, status: &WorkerStatus) -> Option<String> {
        if !self.supervised() || status.running {
            return None;
        }
        status.last_error.as_ref().map(|err| {
            format!(
                "AI worker degraded ({err}). Local Brain graph/search/notes remain active; \
                 install Python 3.11+ with Lattice AI dependencies or set LTCAI_PYTHON for \
                 local embeddings and model inference."
            )
        })
    }

    fn command_text(&self, status: &WorkerStatus) -> String {
        if let Some(command) = &status.command {
            return command.clone();
        }
        if !self.supervised() {
            return format!(
                "external lattice-host at {} (not started here)",
                self.plan.origin
            );
        }
        match &status.last_error {
            Some(error) => format!("unavailable: {error}"),
            None => "not resolved yet".to_string(),
        }
    }
}

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;
