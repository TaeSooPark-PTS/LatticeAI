pub mod agent_bind;
pub mod agent_catalog;
pub mod agent_inference;
pub mod devices;
pub mod discovery;
pub mod document_sources;
pub mod documents;
pub mod harness;
pub mod host_guard;
pub mod isolation;
pub mod kept_prompts;
pub mod metrics;
pub mod mounts;
pub mod observation;
pub mod offline_bundle;
pub mod onedoor;
pub mod org_duty;
pub mod org_guard;
pub mod packs;
pub mod posture;
pub mod product;
pub mod proxy;
pub mod routes;
pub mod scopes;
pub mod screen;
pub mod search;
pub mod sinks;
mod spatial;
pub mod speech;
mod upkeep;
pub mod vault;

use crate::worker_gateway::{allowlist, exec_layer, identity, params, pointer, runtime_api};

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::routing::get;
use axum::Router;
use lattice_ingest::jobs::Scheduler;
use tokio::net::TcpListener;

use crate::supervisor::{
    http_client, probe_health, proxy_client, Supervisor, WorkerMode, WorkerStatus,
};
use posture::{Posture, POSTURE_TTL};

pub trait StatusProvider: Send + Sync + 'static {
    fn status(&self) -> WorkerStatus;
    fn worker_origin(&self) -> String;

    fn worker_mode(&self) -> WorkerMode {
        WorkerMode::Required
    }

    fn worker_token(&self) -> Option<Arc<str>> {
        None
    }
}

impl StatusProvider for Supervisor {
    fn status(&self) -> WorkerStatus {
        Supervisor::status(self)
    }

    fn worker_origin(&self) -> String {
        Supervisor::worker_origin(self)
    }

    fn worker_mode(&self) -> WorkerMode {
        Supervisor::worker_mode(self)
    }

    fn worker_token(&self) -> Option<Arc<str>> {
        Supervisor::worker_token(self).map(|token| token.shared())
    }
}

pub struct GatewayState {
    provider: Arc<dyn StatusProvider>,
    client: lattice_egress::Client,
    proxy_client: lattice_egress::Client,
    db_path: PathBuf,
    agent_root: PathBuf,
    agent_runs_dir: Option<PathBuf>,
    jobs: Option<Arc<Scheduler>>,
    pinned_posture: Option<Posture>,
    observed_posture: Mutex<Option<(Instant, Posture)>>,
    product: Option<Arc<onedoor::OneDoorState>>,
    allowlist: Option<Arc<allowlist::Allowlist>>,
    harness_enabled: bool,
    settings: &'static crate::worker_gateway::settings::GatewaySettings,
    harness: Option<Arc<harness::HarnessRuntime>>,
    supervisor: Option<Supervisor>,
    exec: Arc<exec_layer::RequestExecState>,
    host_policy: Arc<host_guard::HostPolicy>,
    bind: Option<std::net::IpAddr>,
}

impl GatewayState {
    pub fn new(provider: Arc<dyn StatusProvider>) -> Result<Self, GatewayError> {
        let client = http_client().map_err(|err| GatewayError::Client(err.to_string()))?;
        Self::with_client(provider, client)
    }

    pub fn with_client(
        provider: Arc<dyn StatusProvider>,
        client: lattice_egress::Client,
    ) -> Result<Self, GatewayError> {
        let proxy_client = proxy_client().map_err(|err| {
            GatewayError::Client(format!(
                "failed to build no-redirect proxy HTTP client: {err}"
            ))
        })?;
        Ok(Self {
            provider,
            client,
            proxy_client,
            db_path: lattice_base::paths::graph_db_path(),
            agent_root: mounts::default_agent_root(),
            agent_runs_dir: None,
            jobs: None,
            pinned_posture: None,
            observed_posture: Mutex::new(None),
            product: None,
            allowlist: None,
            harness_enabled: crate::worker_gateway::settings::GatewaySettings::current()
                .harness_enabled(),
            settings: crate::worker_gateway::settings::GatewaySettings::current(),
            harness: None,
            supervisor: None,
            exec: Arc::new(exec_layer::RequestExecState::new()),
            host_policy: Arc::new(host_guard::HostPolicy::loopback()),
            bind: None,
        })
    }

    pub fn with_bind(mut self, bind: std::net::IpAddr) -> Self {
        self.bind = Some(bind);
        self
    }

    pub fn host_policy(&self) -> &host_guard::HostPolicy {
        &self.host_policy
    }

    pub fn settings(&self) -> &'static crate::worker_gateway::settings::GatewaySettings {
        self.settings
    }

    pub fn with_supervisor(mut self, supervisor: Supervisor) -> Self {
        self.supervisor = Some(supervisor);
        self
    }

    pub fn with_harness(mut self, runtime: Option<Arc<harness::HarnessRuntime>>) -> Self {
        self.harness_enabled = runtime.is_some();
        self.harness = runtime;
        self
    }

    pub fn harness(&self) -> Option<&Arc<harness::HarnessRuntime>> {
        self.harness.as_ref()
    }

    fn attach_harness(&mut self) {
        if !self.harness_enabled || self.harness.is_some() {
            return;
        }
        if let Some(product) = &self.product {
            self.harness = Some(Arc::new(
                harness::HarnessRuntime::from_product_with_supervisor(
                    product,
                    &self.worker_origin(),
                    self.client.clone(),
                    self.supervisor.clone(),
                ),
            ));
        }
    }

    pub fn with_allowlist(mut self, allowlist: Arc<allowlist::Allowlist>) -> Self {
        self.allowlist = Some(allowlist);
        self
    }

    pub fn allowlist(&self) -> &allowlist::Allowlist {
        match &self.allowlist {
            Some(custom) => custom,
            None => allowlist::Allowlist::shared(),
        }
    }

    pub fn open_product(mut self) -> Result<Self, GatewayError> {
        let provider_origin = Arc::clone(&self.provider);
        let provider_ready = Arc::clone(&self.provider);
        let product = onedoor::OneDoorState::open(
            &self.worker_origin(),
            self.client.clone(),
            &self.agent_root.clone(),
            self.agent_loop_config(),
            self.bind,
        )?;
        let worker_token = self.provider.worker_token();
        let native_runtime = Arc::new(runtime_api::NativeRuntime::with_worker_token(
            Arc::clone(&product.auth),
            product.data_dir.clone(),
            self.client.clone(),
            Arc::new(move || {
                provider_origin
                    .status()
                    .healthy
                    .then(|| provider_origin.worker_origin())
            }),
            Arc::new(move || provider_ready.status().healthy),
            worker_token,
        ));
        let product = Arc::new(product.with_native_runtime(native_runtime));
        self.exec.bind_auth(Arc::clone(&product.auth));
        self.host_policy = Arc::new(host_guard::HostPolicy::from_env(product.auth.config()));
        self.product = Some(product);
        self.attach_harness();
        Ok(self)
    }

    pub fn with_product(mut self, product: Arc<onedoor::OneDoorState>) -> Self {
        self.exec.bind_auth(Arc::clone(&product.auth));
        self.host_policy = Arc::new(host_guard::HostPolicy::from_env(product.auth.config()));
        self.product = Some(product);
        self.attach_harness();
        self
    }

    pub fn product(&self) -> Option<&Arc<onedoor::OneDoorState>> {
        self.product.as_ref()
    }

    pub fn exec_scope(&self) -> &Arc<exec_layer::RequestExecState> {
        &self.exec
    }

    pub fn with_pinned_posture(mut self, posture: Posture) -> Self {
        self.pinned_posture = Some(posture);
        self
    }

    pub fn with_db_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.db_path = path.into();
        self
    }

    pub fn with_agent_root(mut self, path: impl Into<PathBuf>) -> Self {
        self.agent_root = path.into();
        self
    }

    pub fn with_jobs(mut self, scheduler: Arc<Scheduler>) -> Self {
        self.jobs = Some(scheduler);
        self
    }

    pub fn agent_root(&self) -> PathBuf {
        self.agent_root.clone()
    }

    pub fn jobs(&self) -> Option<Arc<Scheduler>> {
        self.jobs.clone()
    }

    pub fn with_agent_runs_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.agent_runs_dir = Some(path.into());
        self
    }

    fn proposal_store(&self) -> Arc<dyn lattice_auth::governance::proposals::ProposalStore> {
        match self.product() {
            Some(product) => Arc::new(product.governance.clone()),
            None => Arc::new(lattice_auth::governance::proposals::JsonProposalStore::from_env()),
        }
    }

    pub fn agent_loop_config(&self) -> lattice_agent::surface::looproutes::LoopConfig {
        let mut config = mounts::agent_loop_config(
            &self.worker_origin(),
            self.client.clone(),
            self.proposal_store(),
        );
        if let Some(dir) = &self.agent_runs_dir {
            config.runs_dir = dir.clone();
        }
        if let Some(product) = self.product() {
            config = config.with_journals(Arc::new(product.agent_changes.clone()));
        }
        config
    }

    pub fn db_path(&self) -> PathBuf {
        self.db_path.clone()
    }

    pub fn db(&self) -> &Path {
        &self.db_path
    }

    pub fn status(&self) -> WorkerStatus {
        self.provider.status()
    }

    pub fn worker_origin(&self) -> String {
        self.provider.worker_origin()
    }

    pub fn client(&self) -> &lattice_egress::Client {
        &self.client
    }

    pub fn proxy_client(&self) -> &lattice_egress::Client {
        &self.proxy_client
    }

    pub fn worker_mode(&self) -> WorkerMode {
        self.provider.worker_mode()
    }

    pub fn worker_optional(&self, status: &WorkerStatus) -> bool {
        match self.worker_mode() {
            WorkerMode::Disabled => true,
            WorkerMode::Auto => status.supervised && status.ready && !status.running,
            WorkerMode::Required => false,
        }
    }

    pub async fn probe_worker_health(&self) -> bool {
        if self.worker_optional(&self.status()) {
            return false;
        }
        let report = probe_health(&self.client, &self.worker_origin()).await;
        self.remember_posture(Posture::from_report(&report));
        report.healthy
    }

    pub async fn worker_posture(&self) -> Posture {
        if let Some(pinned) = self.pinned_posture {
            return pinned;
        }
        if let Some(product) = self.product() {
            return Posture::from_auth(&product.auth);
        }
        if self.worker_optional(&self.status()) {
            return Posture::Unknown;
        }
        if let Some(fresh) = self.cached_posture() {
            return fresh;
        }
        let report = probe_health(&self.client, &self.worker_origin()).await;
        let posture = Posture::from_report(&report);
        self.remember_posture(posture);
        posture
    }

    fn cached_posture(&self) -> Option<Posture> {
        let cache = self.observed_posture.lock().ok()?;
        cache
            .filter(|(at, _)| at.elapsed() < POSTURE_TTL)
            .map(|(_, posture)| posture)
    }

    fn remember_posture(&self, posture: Posture) {
        if let Ok(mut cache) = self.observed_posture.lock() {
            *cache = Some((Instant::now(), posture));
        }
    }
}

impl fmt::Debug for GatewayState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GatewayState")
            .field("worker_origin", &self.worker_origin())
            .field("db_path", &self.db_path)
            .field("agent_root", &self.agent_root)
            .field("jobs", &self.jobs.is_some())
            .field("product", &self.product.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayError {
    NonLoopbackBind(SocketAddr),
    UnauthenticatedPublicBind(SocketAddr),
    Bind(String),
    Serve(String),
    Client(String),
    State(String),
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GatewayError::NonLoopbackBind(addr) => write!(
                f,
                "refusing to bind the lattice-host gateway to {addr}: loopback only"
            ),
            GatewayError::UnauthenticatedPublicBind(addr) => write!(
                f,
                "refusing non-loopback bind {addr} without LATTICEAI_REQUIRE_AUTH=true"
            ),
            GatewayError::Bind(message)
            | GatewayError::Serve(message)
            | GatewayError::Client(message)
            | GatewayError::State(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for GatewayError {}

pub fn ensure_loopback(addr: &SocketAddr) -> Result<(), GatewayError> {
    if addr.ip().is_loopback() {
        Ok(())
    } else {
        Err(GatewayError::NonLoopbackBind(*addr))
    }
}

pub fn ensure_bind_allowed(addr: &SocketAddr, require_auth: bool) -> Result<(), GatewayError> {
    if addr.ip().is_loopback() || require_auth {
        Ok(())
    } else {
        Err(GatewayError::UnauthenticatedPublicBind(*addr))
    }
}

pub fn build_router(state: Arc<GatewayState>) -> exec_layer::HarnessRouter {
    let db = state.db_path();
    let agent_root = state.agent_root();
    let jobs = state.jobs();
    let agent = state.agent_loop_config();
    let mut native = Router::new()
        .route("/host/status", get(routes::host_status))
        .route("/host/diagnostics", get(routes::host_diagnostics))
        .route(
            "/host/diagnostics/export",
            get(routes::host_diagnostics_export),
        )
        .route(
            "/rust/search/hybrid",
            get(search::hybrid).post(search::hybrid),
        )
        .route(
            "/rust/search/keyword",
            get(search::keyword).post(search::keyword),
        )
        .route(
            "/rust/search/vector",
            get(search::vector).post(search::vector),
        )
        .with_state(Arc::clone(&state))
        .merge(mounts::native_router_parts(
            db,
            &agent_root,
            agent,
            jobs,
            state.product().is_none(),
        ));
    if let Some(product) = state.product() {
        native = native.layer(axum::middleware::from_fn_with_state(
            Arc::clone(&product.auth),
            identity::inject_user_role,
        ));
    }
    let native = native.layer(axum::middleware::from_fn_with_state(
        Arc::clone(&state),
        posture::require_open_posture,
    ));

    let mut app = Router::new()
        .route("/host/health", get(routes::host_health))
        .fallback(routes::gateway_fallback)
        .with_state(Arc::clone(&state))
        .merge(native);
    if let Some(product) = state.product() {
        let bind = agent_bind::AgentBindState::from_product(product);
        let iso = isolation::IsolationState::new(Arc::clone(product));
        app = app.merge(product::product_router(product));
        if let Some(runtime) = state.harness() {
            app = app.merge(harness::router(Arc::clone(runtime)));
        }
        app = app
            .layer(axum::middleware::from_fn_with_state(
                iso,
                isolation::enforce_agent_isolation,
            ))
            .layer(axum::middleware::from_fn_with_state(
                bind,
                agent_bind::bind_agent_run,
            ))
            .layer(axum::middleware::from_fn_with_state(
                Arc::clone(&product.signing),
                vault::signing::require,
            ))
            .layer(axum::middleware::from_fn_with_state(
                Arc::clone(&product.auth),
                lattice_auth::csrf_guard,
            ));
    }
    let scope = Arc::clone(state.exec_scope());
    let hosts = Arc::clone(&state.host_policy);
    let token_gate = state.product().map(|product| Arc::clone(&product.auth));
    let mut app = metrics::router(app, state);
    if let Some(auth) = token_gate {
        app = app.layer(axum::middleware::from_fn_with_state(
            Arc::clone(&auth),
            org_guard::enforce_org_policy,
        ));
        app = app.layer(axum::middleware::from_fn_with_state(
            auth,
            host_guard::enforce_local_token,
        ));
    }
    let app = app.layer(axum::middleware::from_fn_with_state(
        hosts,
        host_guard::enforce_host,
    ));
    exec_layer::HarnessRouter::seal(app, scope)
}

pub async fn bind_loopback(addr: SocketAddr) -> Result<TcpListener, GatewayError> {
    ensure_loopback(&addr)?;
    TcpListener::bind(addr)
        .await
        .map_err(|err| GatewayError::Bind(format!("cannot bind gateway on {addr}: {err}")))
}

pub async fn bind_gateway(
    addr: SocketAddr,
    require_auth: bool,
) -> Result<TcpListener, GatewayError> {
    ensure_bind_allowed(&addr, require_auth)?;
    TcpListener::bind(addr)
        .await
        .map_err(|err| GatewayError::Bind(format!("cannot bind gateway on {addr}: {err}")))
}

pub async fn serve_gateway<F>(
    listener: TcpListener,
    state: Arc<GatewayState>,
    shutdown: F,
) -> Result<(), GatewayError>
where
    F: Future<Output = ()> + Send + 'static,
{
    if let Ok(addr) = listener.local_addr() {
        ensure_loopback(&addr)?;
    }
    serve_gateway_inner(listener, state, shutdown).await
}

pub async fn serve_gateway_with_auth_guard<F>(
    listener: TcpListener,
    state: Arc<GatewayState>,
    require_auth: bool,
    shutdown: F,
) -> Result<(), GatewayError>
where
    F: Future<Output = ()> + Send + 'static,
{
    if let Ok(addr) = listener.local_addr() {
        ensure_bind_allowed(&addr, require_auth)?;
    }
    serve_gateway_inner(listener, state, shutdown).await
}

/// Serves the page of a locked data folder until `closed` resolves.
pub(super) async fn serve_door(
    listener: TcpListener,
    door: axum::Router,
    closed: impl Future<Output = ()> + Send + 'static,
) {
    let served = axum::serve(listener, door).with_graceful_shutdown(closed);
    if let Err(error) = served.await {
        tracing::error!("the door of the data folder stopped: {error}");
    }
}

/// Serves the screens of packs on their own origin for as long as the application runs.
pub(super) async fn serve_screens(listener: TcpListener, screens: axum::Router) {
    if let Err(error) = axum::serve(listener, screens).await {
        tracing::warn!("the screens of packs ended: {error}");
    }
}

/// Serves the page of one pack to other devices until `over`.
pub(super) async fn serve_nearby<L, F>(door: L, page: axum::Router, over: F)
where
    L: axum::serve::Listener,
    L::Addr: std::fmt::Debug,
    F: Future<Output = ()> + Send + 'static,
{
    if let Err(error) = axum::serve(door, page).with_graceful_shutdown(over).await {
        tracing::warn!("the nearby address ended: {error}");
    }
}

async fn serve_gateway_inner<F>(
    listener: TcpListener,
    state: Arc<GatewayState>,
    shutdown: F,
) -> Result<(), GatewayError>
where
    F: Future<Output = ()> + Send + 'static,
{
    let roles = state.harness().cloned();
    if let Some(runtime) = &roles {
        for failure in runtime.start_roles().await {
            tracing::warn!("harness role server did not start: {failure}");
        }
    }
    let graph = state.product.as_ref().map(|product| product.graph.clone());
    let answers = state
        .product
        .as_ref()
        .and_then(|product| product.answers.clone());
    let prompts = state.product.as_ref().map(|it| it.kept_prompts.clone());
    let upkeep = upkeep::Upkeep::start(graph, answers, prompts);
    let backups = state.product.as_ref().map(|product| {
        let backups = Arc::clone(&product.backups);
        let daily = Arc::clone(&backups).daily(product.data_dir.clone());
        let service = lattice_base::resource::tasks::spawn_service(
            "host.daily_backup",
            lattice_base::resource::WorkClass::Maintenance,
            daily,
        );
        (backups, service)
    });
    let devices = state.product.as_ref().map(|product| {
        lattice_base::resource::tasks::spawn_service(
            "host.devices",
            lattice_base::resource::WorkClass::Background,
            Arc::clone(&product.devices).run(),
        )
    });
    let duty = state.product.as_ref().map(|product| {
        lattice_base::resource::tasks::spawn_service(
            "host.organization_duty",
            lattice_base::resource::WorkClass::Background,
            org_duty::OrgDuty::new(Arc::clone(&product.auth)).run(),
        )
    });
    let noticing = state.product.as_ref().map(|product| {
        [
            lattice_base::resource::tasks::spawn_service(
                "host.observation",
                lattice_base::resource::WorkClass::Background,
                Arc::clone(&product.observation).run(),
            ),
            lattice_base::resource::tasks::spawn_service(
                "host.memory_consolidation",
                lattice_base::resource::WorkClass::Maintenance,
                Arc::clone(&product.observation).consolidate_when_idle(),
            ),
        ]
    });
    let served = axum::serve(
        metrics::MeasuredListener(listener),
        build_router(state).into_make_service_with_connect_info::<metrics::Connection>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .map_err(|err| GatewayError::Serve(err.to_string()));
    if let Some(runtime) = roles {
        runtime.stop_roles().await;
    }
    if let Some(devices) = devices {
        devices.abort();
        // WHY: an aborted task ends with an error by design, and the ports are free after it.
        let _ = devices.await;
    }
    for task in noticing.into_iter().flatten().chain(duty) {
        task.abort();
        // WHY: an aborted task ends with an error by design.
        let _ = task.await;
    }
    if let Some((backups, daily)) = backups {
        backups.halt();
        daily.abort();
        // WHY: an aborted task ends with an error by design.
        let _ = daily.await;
    }
    upkeep.stop().await;
    if let Err(error) = tokio::task::spawn_blocking(lattice_search::hnsw::flush_dirty).await {
        tracing::warn!("ANN shutdown flush failed: {error}")
    }
    if let Err(error) = tokio::task::spawn_blocking(lattice_auth::flush_audit).await {
        tracing::warn!("audit shutdown flush failed: {error}")
    }
    served
}

#[cfg(test)]
mod tests;
