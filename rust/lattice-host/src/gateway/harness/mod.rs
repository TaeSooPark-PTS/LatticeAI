pub mod actionable;
pub mod control;
pub mod engines;
pub mod images;
pub mod media;
pub mod media_runtime;
pub mod model_setup;
pub mod models;
pub mod retrieval_models;
pub mod run;
pub mod setup_jobs;

use lattice_harness_support::{memory, registry, summary, verifier};

use std::path::Path;
use std::sync::{Arc, OnceLock};

use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use axum::Router;
use lattice_agent::surface::worker::WorkerClient;
use lattice_auth::AuthState;
use lattice_computer::AtomicKillSwitch;
use lattice_governance_core::policy::DefaultPolicyEngine;
use lattice_governance_core::proposals::ProposalStore;
use lattice_harness::orchestrator::OrchestratorConfig;
use lattice_harness_api::model::ModelRouter;
use lattice_harness_api::security::{PolicyEngine, ProcessRole, SecretStore};
use lattice_ipc::{IpcClient, KeychainSecretStore};
use lattice_memory::{JsonlTrajectorySink, SqliteMemoryStore, TrajectorySinkConfig};
use lattice_rag::{ImageIndex, TreeSitterCodeGraph};
use lattice_resource::slots::UnifiedMemorySlots;

use super::onedoor::OneDoorState;
use crate::supervisor::roles::{RoleServerState, RoleServers};
use lattice_harness_api::modality::{Modality, ModalityState, ModalityStatus};
use media_runtime::{generation_enabled, MediaLoader, MediaRuntime, OnnxMediaLoader};
use retrieval_models::{BackendStatus, RetrievalModels};
use setup_jobs::SetupJobs;

use lattice_gateway_core::settings::{physical_memory_mb, HarnessSettings};

pub struct HarnessRuntime {
    settings: HarnessSettings,
    policy: Arc<DefaultPolicyEngine>,
    kill_switch: AtomicKillSwitch,
    proposals: Arc<dyn ProposalStore>,
    auth: Arc<AuthState>,
    worker: WorkerClient,
    secrets: Arc<dyn SecretStore>,
    router_override: Option<Arc<dyn ModelRouter>>,
    config: OrchestratorConfig,
    roles: RoleServers,
    sandbox_client: Arc<IpcClient>,
    computer_client: Arc<IpcClient>,
    memory: OnceLock<Option<Arc<SqliteMemoryStore>>>,
    trajectories: OnceLock<Option<Arc<JsonlTrajectorySink>>>,
    images: OnceLock<Result<Arc<ImageIndex>, String>>,
    slots: Arc<UnifiedMemorySlots>,
    ledger: Arc<lattice_resource::MemoryLedger>,
    cpu_governor: Arc<lattice_resource::CpuGovernor>,
    bm25_consumer: Arc<dyn lattice_resource::MemoryConsumer>,
    hnsw_consumer: Arc<dyn lattice_resource::MemoryConsumer>,
    sqlite_consumer: Option<Arc<dyn lattice_resource::MemoryConsumer>>,
    memory_monitor: Arc<memory::MemoryMonitor>,
    kv_store: Arc<lattice_harness::kv_store::KvSessionStore>,
    capability_store: Arc<lattice_harness::capability_store::CapabilityStore>,
    code_graph: Arc<TreeSitterCodeGraph>,
    retrieval: Arc<RetrievalModels>,
    media: Arc<MediaRuntime>,
    setup_jobs: Arc<SetupJobs>,
    engines: lattice_resource::engines::EngineController,
    resolver: Option<Arc<dyn lattice_auth::WorkspaceResolver>>,
}

impl HarnessRuntime {
    pub fn new(
        settings: HarnessSettings,
        auth: Arc<AuthState>,
        proposals: Arc<dyn ProposalStore>,
        worker: WorkerClient,
    ) -> Self {
        Self::with_kill_switch(settings, auth, proposals, worker, AtomicKillSwitch::new())
    }

    pub fn with_kill_switch(
        settings: HarnessSettings,
        auth: Arc<AuthState>,
        proposals: Arc<dyn ProposalStore>,
        worker: WorkerClient,
        kill_switch: AtomicKillSwitch,
    ) -> Self {
        let retrieval = Arc::new(RetrievalModels::new(&settings.data_dir));
        Self::assemble(settings, auth, proposals, worker, kill_switch, retrieval)
    }

    fn assemble(
        settings: HarnessSettings,
        auth: Arc<AuthState>,
        proposals: Arc<dyn ProposalStore>,
        worker: WorkerClient,
        kill_switch: AtomicKillSwitch,
        retrieval: Arc<RetrievalModels>,
    ) -> Self {
        let policy = Arc::new(DefaultPolicyEngine::new(settings.policy_config()));
        let engine: Arc<dyn PolicyEngine> = policy.clone();
        let secrets: Arc<dyn SecretStore> = Arc::new(KeychainSecretStore::new(engine.clone()));
        let roles = RoleServers::new(
            &settings.data_dir,
            &settings.workspace_root,
            engine,
            kill_switch.clone(),
            Arc::clone(&retrieval),
        );
        let sandbox_client = Arc::new(IpcClient::new(
            &settings.data_dir,
            ProcessRole::Orchestrator,
            ProcessRole::CodeSandboxWorker,
        ));
        let computer_client = Arc::new(IpcClient::new(
            &settings.data_dir,
            ProcessRole::Orchestrator,
            ProcessRole::ComputerUseAgent,
        ));
        let code_graph = Arc::new(TreeSitterCodeGraph::new(&settings.workspace_root));
        let budget_plan = lattice_resource::MemoryBudgetPlan::from_host();
        let ledger = Arc::new(lattice_resource::MemoryLedger::new(budget_plan));
        let memory_monitor = memory::MemoryMonitor::new(Arc::clone(&ledger));
        let bm25_consumer: Arc<dyn lattice_resource::MemoryConsumer> =
            Arc::new(lattice_retrieval_engine::GlobalBm25MemoryConsumer);
        ledger.register(&bm25_consumer);
        let hnsw_consumer: Arc<dyn lattice_resource::MemoryConsumer> =
            Arc::new(lattice_retrieval_engine::native_hnsw::GlobalHnswMemoryConsumer);
        ledger.register(&hnsw_consumer);
        let cpu_governor = Arc::clone(lattice_resource::CpuGovernor::process());
        let slots = Arc::new(UnifiedMemorySlots::new(
            budget_plan.total_mb().max(physical_memory_mb()),
            budget_plan.system_reserve_mb().min(budget_plan.total_mb()),
        ));
        let slots_consumer: Arc<dyn lattice_resource::MemoryConsumer> = slots.clone();
        ledger.register(&slots_consumer);
        let env = retrieval.env();
        let loader: Arc<dyn MediaLoader> =
            Arc::new(OnnxMediaLoader::new(&settings.data_dir, Arc::clone(&env)));
        let media = Arc::new(MediaRuntime::new(
            loader,
            Arc::clone(&slots),
            generation_enabled(&env),
        ));
        let engines = lattice_resource::engines::EngineController::builder()
            .register(Arc::new(engines::OrtEngine::new(
                Arc::clone(&retrieval),
                Arc::clone(&media),
            )))
            .build();
        let capability_store = Arc::new(lattice_harness::capability_store::CapabilityStore::new(
            &settings.data_dir,
        ));
        let _ = capability_store.migrate_legacy();
        let kv_store = Arc::new(lattice_harness::kv_store::KvSessionStore::new(
            &settings.data_dir,
            lattice_harness::kv_store::DEFAULT_KV_CACHE_BUDGET_BYTES,
        ));
        Self {
            slots,
            ledger,
            cpu_governor,
            bm25_consumer,
            hnsw_consumer,
            sqlite_consumer: None,
            memory_monitor,
            kv_store,
            capability_store,
            media,
            setup_jobs: Arc::new(SetupJobs::default()),
            engines,
            code_graph,
            retrieval,
            settings,
            policy,
            kill_switch,
            proposals,
            auth,
            worker,
            secrets,
            router_override: None,
            config: OrchestratorConfig::default(),
            roles,
            sandbox_client,
            computer_client,
            memory: OnceLock::new(),
            trajectories: OnceLock::new(),
            images: OnceLock::new(),
            resolver: None,
        }
    }

    pub fn from_product(
        product: &OneDoorState,
        worker_origin: &str,
        client: reqwest::Client,
    ) -> Self {
        Self::from_product_with_supervisor(product, worker_origin, client, None)
    }

    pub fn from_product_with_supervisor(
        product: &OneDoorState,
        worker_origin: &str,
        client: reqwest::Client,
        supervisor: Option<lattice_supervisor::Supervisor>,
    ) -> Self {
        let mut runtime = Self::assemble(
            HarnessSettings::new(&product.data_dir, &product.agent_root)
                .with_brain_dir(&product.brain_dir),
            Arc::clone(&product.auth),
            Arc::new(product.governance.clone()),
            WorkerClient::with_client(worker_origin, client),
            product.pointer.kill_switch().clone(),
            Arc::clone(&product.retrieval_models),
        );
        runtime.resolver =
            Some(Arc::clone(&product.resolver) as Arc<dyn lattice_auth::WorkspaceResolver>);
        let _ = product
            .native_runtime
            .models
            .install_cpu_governor(Arc::clone(&runtime.cpu_governor));
        product
            .native_runtime
            .models
            .install_resource_port(runtime.ledger.clone());
        let sqlite_consumer: Arc<dyn lattice_resource::MemoryConsumer> =
            Arc::new(memory::SqliteStoreConsumer::new(Arc::clone(&product.store)));
        runtime.ledger.register(&sqlite_consumer);
        runtime.sqlite_consumer = Some(sqlite_consumer);
        runtime.engines = engines::build_controller(
            supervisor,
            &product.native_runtime,
            Arc::clone(&product.retrieval_models),
            Arc::clone(&runtime.media),
        );
        runtime
    }

    pub fn engines(&self) -> &lattice_resource::engines::EngineController {
        &self.engines
    }

    pub fn with_engines(mut self, engines: lattice_resource::engines::EngineController) -> Self {
        self.engines = engines;
        self
    }

    pub fn with_router(mut self, router: Arc<dyn ModelRouter>) -> Self {
        self.router_override = Some(router);
        self
    }

    pub fn with_media_runtime(mut self, media: MediaRuntime) -> Self {
        self.media = Arc::new(media);
        self
    }

    pub fn with_setup_jobs(mut self, jobs: SetupJobs) -> Self {
        self.setup_jobs = Arc::new(jobs);
        self
    }

    pub fn media(&self) -> Arc<MediaRuntime> {
        Arc::clone(&self.media)
    }

    pub fn setup_jobs(&self) -> Arc<SetupJobs> {
        Arc::clone(&self.setup_jobs)
    }

    pub async fn modalities(&self) -> Vec<ModalityStatus> {
        let loaded = self.retrieval.current().await;
        let mut bm25 = ModalityStatus::new(Modality::Bm25, ModalityState::Ready);
        bm25.model_id = Some("bm25".into());
        let text_model = loaded
            .embedder
            .as_ref()
            .map(|embedder| embedder.index_model_id());
        let image_model = loaded
            .vision_encoder
            .as_ref()
            .map(|encoder| encoder.model_id());
        let rerank_model = loaded.rerank.model.clone();
        vec![
            bm25,
            search_status(Modality::TextEmbed, &loaded.embedding, text_model),
            search_status(Modality::ImageEmbed, &loaded.vision, image_model),
            search_status(Modality::Rerank, &loaded.rerank, rerank_model),
            self.media.status(Modality::ImageCaption),
            self.media.status(Modality::ImageGeneration),
        ]
    }

    pub fn with_secret_store(mut self, secrets: Arc<dyn SecretStore>) -> Self {
        self.secrets = secrets;
        self
    }

    pub fn with_orchestrator_config(mut self, config: OrchestratorConfig) -> Self {
        self.config = config;
        self
    }

    pub fn with_resolver(mut self, resolver: Arc<dyn lattice_auth::WorkspaceResolver>) -> Self {
        self.resolver = Some(resolver);
        self
    }

    pub fn resolver(&self) -> Option<&dyn lattice_auth::WorkspaceResolver> {
        self.resolver.as_deref()
    }

    pub fn skills_dir(&self) -> std::path::PathBuf {
        crate::gateway::agent_catalog::skills_dir_for(Arc::clone(&self.auth), self.data_dir())
    }

    pub fn settings(&self) -> &HarnessSettings {
        &self.settings
    }

    pub fn data_dir(&self) -> &Path {
        &self.settings.data_dir
    }

    pub fn policy(&self) -> Arc<dyn PolicyEngine> {
        self.policy.clone()
    }

    pub fn kill_switch(&self) -> &AtomicKillSwitch {
        &self.kill_switch
    }

    pub fn proposals(&self) -> Arc<dyn ProposalStore> {
        Arc::clone(&self.proposals)
    }

    pub fn auth(&self) -> &Arc<AuthState> {
        &self.auth
    }

    pub fn worker(&self) -> &WorkerClient {
        &self.worker
    }

    pub fn secrets(&self) -> Arc<dyn SecretStore> {
        Arc::clone(&self.secrets)
    }

    pub fn orchestrator_config(&self) -> &OrchestratorConfig {
        &self.config
    }

    pub fn sandbox_client(&self) -> Arc<IpcClient> {
        Arc::clone(&self.sandbox_client)
    }

    pub fn computer_client(&self) -> Arc<IpcClient> {
        Arc::clone(&self.computer_client)
    }

    pub fn router(&self) -> Option<Arc<dyn ModelRouter>> {
        match &self.router_override {
            Some(router) => Some(Arc::clone(router)),
            None => models::configured_router(
                &self.settings.data_dir,
                self.policy(),
                self.secrets(),
                &self.slots,
            ),
        }
    }

    pub fn slots(&self) -> Arc<UnifiedMemorySlots> {
        Arc::clone(&self.slots)
    }

    pub fn ledger(&self) -> Arc<lattice_resource::MemoryLedger> {
        Arc::clone(&self.ledger)
    }

    pub fn memory_monitor(&self) -> Arc<memory::MemoryMonitor> {
        Arc::clone(&self.memory_monitor)
    }

    pub fn kv_store(&self) -> Arc<lattice_harness::kv_store::KvSessionStore> {
        Arc::clone(&self.kv_store)
    }

    pub fn capability_store(&self) -> Arc<lattice_harness::capability_store::CapabilityStore> {
        Arc::clone(&self.capability_store)
    }

    pub fn check_model_drift(
        &self,
        events: &[lattice_harness_api::exec::InferenceEvent],
        baseline_repair_rate: f32,
        baseline_needs_review_rate: f32,
        baseline_loop_rate: f32,
    ) -> lattice_harness::capability_probe::DriftVerdict {
        let total = events.len().max(1) as f32;
        let repair_rate = events.iter().filter(|e| !e.repairs.is_empty()).count() as f32 / total;
        let loop_rate = events
            .iter()
            .filter(|e| {
                e.decisions
                    .contains(&lattice_harness_api::model::DecisionCode::LoopGuardTriggered)
            })
            .count() as f32
            / total;
        let baseline = lattice_harness::capability_probe::DriftBaseline {
            repairs_rate: baseline_repair_rate,
            needs_review_rate: baseline_needs_review_rate,
            loop_guard_rate: baseline_loop_rate,
        };
        let observed = lattice_harness::capability_probe::DriftBaseline {
            repairs_rate: repair_rate,
            needs_review_rate: baseline_needs_review_rate,
            loop_guard_rate: loop_rate,
        };
        lattice_harness::capability_probe::check_drift(baseline, observed, 0.15)
    }

    pub fn cpu_governor(&self) -> Arc<lattice_resource::CpuGovernor> {
        Arc::clone(&self.cpu_governor)
    }

    pub fn bm25_memory_consumer(&self) -> Arc<dyn lattice_resource::MemoryConsumer> {
        Arc::clone(&self.bm25_consumer)
    }

    pub fn hnsw_memory_consumer(&self) -> Arc<dyn lattice_resource::MemoryConsumer> {
        Arc::clone(&self.hnsw_consumer)
    }

    pub fn code_graph(&self) -> Arc<TreeSitterCodeGraph> {
        Arc::clone(&self.code_graph)
    }

    pub fn retrieval_models(&self) -> Arc<RetrievalModels> {
        Arc::clone(&self.retrieval)
    }

    pub fn memory(&self) -> Option<Arc<SqliteMemoryStore>> {
        self.memory
            .get_or_init(|| {
                SqliteMemoryStore::open_in(&self.settings.data_dir)
                    .map(Arc::new)
                    .map_err(|error| {
                        eprintln!("lattice-host: harness memory store unavailable: {error}");
                    })
                    .ok()
            })
            .clone()
    }

    pub fn image_index(&self) -> Result<Arc<ImageIndex>, String> {
        self.images
            .get_or_init(|| {
                ImageIndex::open_in(&self.settings.data_dir)
                    .map(Arc::new)
                    .map_err(|error| error.to_string())
            })
            .clone()
    }

    pub fn trajectories(&self) -> Option<Arc<JsonlTrajectorySink>> {
        self.trajectories
            .get_or_init(|| {
                JsonlTrajectorySink::start(TrajectorySinkConfig::new(&self.settings.data_dir))
                    .map(Arc::new)
                    .map_err(|error| {
                        eprintln!("lattice-host: harness trajectory sink unavailable: {error}");
                    })
                    .ok()
            })
            .clone()
    }

    pub async fn start_roles(&self) -> Vec<String> {
        self.memory_monitor.start(memory::RECONCILE_INTERVAL);
        self.roles.start().await
    }

    pub async fn stop_roles(&self) {
        self.memory_monitor.stop();
        self.roles.shutdown().await;
        if let Some(Some(sink)) = self.trajectories.get() {
            let _ = sink.flush();
        }
    }

    pub async fn role_states(&self) -> Vec<RoleServerState> {
        self.roles.snapshot().await
    }
}

impl registry::RegistryHost for HarnessRuntime {
    fn workspace_root(&self) -> &Path {
        &self.settings.workspace_root
    }

    fn brain_dir(&self) -> &Path {
        &self.settings.brain_dir
    }

    fn worker(&self) -> &WorkerClient {
        &self.worker
    }

    fn tool_catalog(&self) -> Arc<dyn lattice_agent::tools::catalog::ToolCatalog> {
        Arc::new(
            crate::gateway::agent_catalog::PlatformCatalog::new(self.skills_dir()).with_extra_dir(
                lattice_core::task_spec::skill::task_skills_dir(self.data_dir()),
            ),
        )
    }

    fn sandbox_client(&self) -> Arc<IpcClient> {
        Arc::clone(&self.sandbox_client)
    }

    fn computer_client(&self) -> Arc<IpcClient> {
        Arc::clone(&self.computer_client)
    }
}

pub fn search_status(
    modality: Modality,
    backend: &BackendStatus,
    model_id: Option<String>,
) -> ModalityStatus {
    let state = match backend.state.as_str() {
        "ready" => ModalityState::Ready,
        "not_installed" | "unloaded" => ModalityState::NotInstalled,
        "disabled" => ModalityState::Disabled,
        _ => ModalityState::Refused,
    };
    let mut status = ModalityStatus::new(modality, state);
    status.model_id = model_id;
    status.provider = backend.provider.clone();
    status.resident = state == ModalityState::Ready;
    status.detail = backend.detail.clone();
    status
}

pub fn router(runtime: Arc<HarnessRuntime>) -> Router {
    Router::new()
        .route("/harness/run", post(run::run))
        .route("/harness/status", get(control::status))
        .route("/harness/engines", get(engines::list_engines))
        .route("/harness/engines/{engine}", post(engines::command_engine))
        .route("/harness/engines/{engine}/on", post(engines::turn_on))
        .route("/harness/engines/{engine}/off", post(engines::turn_off))
        .route("/harness/kill", post(control::kill))
        .route("/harness/secrets/migrate", post(control::migrate_secrets))
        .route("/harness/secrets/restore", post(control::restore_secrets))
        .route("/harness/models/setup", post(model_setup::setup))
        .route("/harness/models/setup/progress", get(model_setup::progress))
        .route("/harness/models/setup/cancel", post(model_setup::cancel))
        .route(
            "/harness/models/recommended",
            get(model_setup::recommended_models),
        )
        .route("/harness/modalities", get(media::modalities))
        .route(
            "/harness/images/caption",
            post(media::caption).layer(DefaultBodyLimit::max(images::MAX_REQUEST_BYTES)),
        )
        .route("/harness/images/caption/status", get(media::caption_status))
        .route("/harness/images/generate", post(media::generate))
        .route(
            "/harness/images/generate/status",
            get(media::generate_status),
        )
        .route("/harness/images/status", get(images::status))
        .route(
            "/harness/images/index",
            post(images::index).layer(DefaultBodyLimit::max(images::MAX_REQUEST_BYTES)),
        )
        .route(
            "/harness/images/search",
            post(images::search).layer(DefaultBodyLimit::max(images::MAX_REQUEST_BYTES)),
        )
        .route("/harness/images/remove", post(images::remove))
        .with_state(runtime)
}

pub const MOUNTED: &[(&str, &str)] = &[
    ("POST", "/harness/run"),
    ("GET", "/harness/status"),
    ("GET", "/harness/engines"),
    ("POST", "/harness/engines/:engine"),
    ("POST", "/harness/engines/:engine/on"),
    ("POST", "/harness/engines/:engine/off"),
    ("POST", "/harness/kill"),
    ("POST", "/harness/secrets/migrate"),
    ("POST", "/harness/secrets/restore"),
    ("POST", "/harness/models/setup"),
    ("GET", "/harness/models/setup/progress"),
    ("POST", "/harness/models/setup/cancel"),
    ("GET", "/harness/models/recommended"),
    ("GET", "/harness/modalities"),
    ("POST", "/harness/images/caption"),
    ("GET", "/harness/images/caption/status"),
    ("POST", "/harness/images/generate"),
    ("GET", "/harness/images/generate/status"),
    ("GET", "/harness/images/status"),
    ("POST", "/harness/images/index"),
    ("POST", "/harness/images/search"),
    ("POST", "/harness/images/remove"),
];
