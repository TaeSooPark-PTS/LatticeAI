use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_agent::surface::looproutes::LoopConfig;
use lattice_agent::tools::bench::CodeBench;
use lattice_agent::tools::sandbox::Workspace;
use lattice_auth::{AuthConfig, AuthState};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_egress::worker::WorkerSeamClient;
use lattice_graph_store::graph_write::{BrainIngestEvent, GraphWriter};
use lattice_platform_agent::governance::agent_changes::ActionRecoveryLedger;
use lattice_platform_agent::governance::erasure::{erase, Gone};
use lattice_platform_agent::governance::hooks::{HooksStore, NativeHookSink};
use lattice_platform_agent::governance::workflow_designer::{
    BrainEventPayload, LocalGraphSink, WorkflowDesignerState,
};
use lattice_retrieval::answer_cache::AnswerCache;

use super::agent_catalog::{self, PlatformCatalog};
use super::kept_prompts::KeptPrompts;
use lattice_platform::review_queue::GovernanceState;
use lattice_platform::workspaceos::workspace::{WorkspaceDeps, WorkspaceService, WorkspaceState};

use super::harness::retrieval_models::{self, RetrievalModels};
use super::pointer::NativePointer;
use super::GatewayError;
use lattice_egress::text_models::TextModels;

pub const BLOB_DIR: &str = lattice_base::store::tables::state_files::KNOWLEDGE_GRAPH_BLOBS;

const STATIC_SEARCH_DEPTH: usize = 6;

pub struct OneDoorState {
    pub config: RuntimeConfig,
    pub store: Arc<Store>,
    pub graph: GraphWriter,
    /// Answers that may be given again. `None` when they are switched off or cannot be kept.
    pub answers: Option<Arc<AnswerCache>>,
    pub auth: Arc<AuthState>,
    pub seam: WorkerSeamClient,
    pub client: lattice_egress::Client,
    pub data_dir: PathBuf,
    pub agent_root: PathBuf,
    pub workspace: Workspace,
    pub brain_dir: PathBuf,
    pub static_dir: PathBuf,
    pub workspace_state: WorkspaceState,
    pub resolver: Arc<WorkspaceService>,
    pub governance: GovernanceState,
    pub workflow_designer: WorkflowDesignerState,
    pub devices: Arc<super::devices::Devices>,
    pub observation: Arc<super::observation::Observation>,
    pub signing: Arc<super::vault::signing::Signing>,
    pub backups: Arc<super::vault::backups::Backups>,
    pub hooks: HooksStore,
    pub loop_config: LoopConfig,
    pub agent_changes: ActionRecoveryLedger,
    pub pointer: Arc<NativePointer>,
    pub local_approvals: Arc<lattice_ingest::local_files_api::LocalApprovals>,
    pub retrieval_models: Arc<RetrievalModels>,
    pub text_models: TextModels,
    pub native_runtime: Arc<super::runtime_api::NativeRuntime>,
    pub kept_prompts: KeptPrompts,
    pub chat_coverage: Arc<lattice_harness_api::coverage::GatewayCoverage>,
    /// Shared by everything that writes or deletes chat answers.
    pub publication: Arc<lattice_chat::PublicationGate>,
    pub workspace_writer: Arc<dyn lattice_search::state::wsos::StateWriter>,
}

fn code_sandbox(data_dir: &Path) -> lattice_sandbox::SandboxConfig {
    let mut config = lattice_sandbox::SandboxConfig::new(data_dir);
    // WHY: asking the system log for refusals takes seconds, and a test is run up to 400 times.
    config.kernel_log_denials = false;
    config
}

/// Deletes what agent runs left behind for an account or a workspace that is gone.
pub(super) fn erase_kept(governance: &GovernanceState, gone: Gone<'_>) {
    if let Err(error) = erase(governance, gone) {
        tracing::error!("what agent runs kept was not deleted: {error}");
    }
}

fn open_answers(store: &Arc<Store>, data_dir: &Path) -> Option<Arc<AnswerCache>> {
    let path = data_dir.join(lattice_base::store::tables::state_files::ANSWER_CACHE);
    match AnswerCache::from_env(Arc::clone(store), &path)? {
        Ok(answers) => Some(Arc::new(answers)),
        Err(error) => {
            tracing::warn!("earlier answers cannot be kept: {error}");
            None
        }
    }
}

/// Has to come before anything reads the data folder, its settings included.
fn open_data_folder(config: &RuntimeConfig) -> Result<(), GatewayError> {
    super::vault::start::prepare(config.data_dir())
        .map_err(|error| GatewayError::State(error.to_string()))?;
    let undone = lattice_platform::portability::undo_interrupted_restore(config.data_dir())
        .map_err(|error| {
            GatewayError::State(format!("cannot undo an interrupted restore: {error}"))
        })?;
    if undone {
        tracing::warn!("a restore that was cut off has been undone");
    }
    Ok(())
}

impl OneDoorState {
    pub fn open(
        worker_origin: &str,
        client: lattice_egress::Client,
        agent_root: &Path,
        loop_config: LoopConfig,
        bind: Option<std::net::IpAddr>,
    ) -> Result<Self, GatewayError> {
        let config = RuntimeConfig::from_env().with_worker_origin(worker_origin);
        open_data_folder(&config)?;
        let mut auth = AuthConfig::from_env()
            .with_stored_sso()
            .with_local_token_default(lattice_auth::LocalTokenPolicy::Required);
        if let Some(bind) = bind {
            auth = auth.with_bind(bind);
        }
        Self::open_with_auth(config, worker_origin, client, agent_root, loop_config, auth)
    }

    pub fn open_with_config(
        config: RuntimeConfig,
        worker_origin: &str,
        client: lattice_egress::Client,
        agent_root: &Path,
        loop_config: LoopConfig,
    ) -> Result<Self, GatewayError> {
        open_data_folder(&config)?;
        Self::open_with_auth(
            config,
            worker_origin,
            client,
            agent_root,
            loop_config,
            AuthConfig::from_env().with_stored_sso(),
        )
    }

    pub fn open_with_auth(
        config: RuntimeConfig,
        worker_origin: &str,
        client: lattice_egress::Client,
        agent_root: &Path,
        loop_config: LoopConfig,
        auth_config: AuthConfig,
    ) -> Result<Self, GatewayError> {
        open_data_folder(&config)?;
        let data_dir = config.data_dir().to_path_buf();
        let store = Arc::new(
            config
                .open_store()
                .map_err(|err| GatewayError::State(format!("cannot open the brain: {err}")))?,
        );
        let auth = AuthState::new(auth_config);
        auth.set_audit_sink(Arc::new(super::sinks::PlatformAuthAudit::new(&data_dir)));
        let seam = WorkerSeamClient::with_client(client.clone(), worker_origin);

        let workspace = Workspace::new(agent_root).map_err(|err| {
            GatewayError::State(format!(
                "cannot use {} as the agent workspace: {err}",
                agent_root.display()
            ))
        })?;

        let workspace_state = WorkspaceState::new(Arc::clone(&auth), &data_dir);
        let governance = GovernanceState::with_store(
            Arc::clone(&auth),
            Arc::clone(&workspace_state.store),
            agent_root,
            Some(seam.clone()),
        );
        let workflow_designer = WorkflowDesignerState::new(Arc::clone(&auth), &data_dir)
            .with_graph(Arc::new(LocalGraphSink))
            .with_governance(governance.clone());
        let triggers = workflow_designer.triggers();
        let graph = GraphWriter::open(Arc::clone(&store), data_dir.join(BLOB_DIR))
            .map_err(|err| GatewayError::State(format!("cannot open the graph writer: {err}")))?
            .with_ingest_listener(Arc::new(move |event: &BrainIngestEvent| {
                if event.duplicate {
                    return;
                }
                let payload = BrainEventPayload {
                    node_id: event.node_id.clone(),
                    title: event.title.clone(),
                    source_type: event.source_type.clone(),
                    workspace_id: event.workspace_id.clone(),
                    owner: event.owner.clone(),
                    visibility: Some(event.visibility.clone()),
                };
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs_f64();
                let engine = Arc::clone(&triggers);
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn_blocking(move || {
                        let _ = engine.dispatch_brain_event(&payload, now);
                    });
                } else {
                    let _ = engine.dispatch_brain_event(&payload, now);
                }
            }));

        graph
            .store()
            .with_read_conn(lattice_graph_store::serve_lineage)
            .map_err(|e| GatewayError::State(e.to_string()))?;
        lattice_search::bm25::changes::install(&graph)
            .map_err(|e| GatewayError::State(e.to_string()))?;
        graph
            .reset_interrupted_spatial_exports()
            .map_err(|e| GatewayError::State(e.to_string()))?;
        let answers = open_answers(&store, &data_dir);
        let kept_prompts = KeptPrompts::open(&data_dir, &store);
        let forgotten = kept_prompts.clone();
        let kept = governance.clone();
        let workspace_state = workspace_state
            .with_deps(WorkspaceDeps {
                seam: lattice_platform::workspaceos::workspace::GraphSeam::Native(graph.clone()),
                ..WorkspaceDeps::default()
            })
            .with_worker(seam.clone())
            .with_workspace_archived_hook(Arc::new(move |workspace_id| {
                forgotten.forget_workspace(workspace_id);
                erase_kept(&kept, Gone::Workspace(workspace_id));
            }));
        let resolver = Arc::new(workspace_state.resolver());
        let agent_changes = ActionRecoveryLedger::new(governance.clone());
        match agent_changes.recover_interrupted() {
            Ok(0) => {}
            Ok(runs) => tracing::info!(runs, "took back agent runs that were cut off"),
            Err(error) => tracing::error!("agent runs that were cut off stay as they are: {error}"),
        }
        let sandbox = lattice_harness::sandbox::GovernedSandbox::new(
            lattice_sandbox::platform_executor(code_sandbox(&data_dir)),
        );
        let loop_config = loop_config
            .with_bench(Arc::new(CodeBench::new(
                Arc::new(sandbox),
                data_dir.join(lattice_base::store::tables::state_files::CODE_BENCH),
            )))
            .with_journals(Arc::new(agent_changes.clone()))
            .with_proposals(Arc::new(governance.clone()))
            .with_procedures(Arc::new(
                lattice_platform_agent::governance::learned_procedures::ProcedureLedger::new(
                    governance.clone(),
                ),
            ));
        let shared_writer = Arc::new(SharedStateWriter(Arc::clone(&workspace_state.store)));
        lattice_auth::governance::proposals::install_document_writer(shared_writer.clone());
        let hooks = HooksStore::open(&data_dir);
        let loop_config =
            loop_config.with_hooks(Arc::new(NativeHookSink::new(hooks.clone(), "agent")));
        let loop_config = loop_config.with_catalog(Arc::new(
            PlatformCatalog::new(agent_catalog::skills_dir_for(Arc::clone(&auth), &data_dir))
                .with_extra_dir(lattice_knowledge::task_spec::skill::task_skills_dir(
                    &data_dir,
                )),
        ));
        let pointer = Arc::new(NativePointer::new(&data_dir, agent_root));
        let loop_config = loop_config
            .with_pointer(pointer.clone())
            .with_formats(Arc::new(
                lattice_platform_agent::governance::document_edits::PipelineFormats,
            ))
            .with_sources(Arc::new(super::document_sources::GraphSources(
                graph.clone(),
            )));
        let retrieval_models = Arc::new(RetrievalModels::new(&data_dir));
        let text_models = retrieval_models::text_models(&retrieval_models);
        let devices = Arc::new(super::devices::Devices::new(super::devices::Parts {
            data_dir: data_dir.clone(),
            blobs: data_dir.join(BLOB_DIR),
            graph: graph.clone(),
            governance: governance.clone(),
            models: text_models.clone(),
            designer: workflow_designer.clone(),
        }));
        let observation = {
            let switch = pointer.kill_switch().clone();
            let eyes = switch.clone();
            Arc::new(super::observation::Observation::new(
                super::observation::Parts {
                    data_dir: data_dir.clone(),
                    policy: lattice_auth::governance::policy::DefaultPolicyEngine::new(
                        crate::worker_gateway::settings::HarnessSettings::new(
                            &data_dir, agent_root,
                        )
                        .policy_config(),
                    ),
                    switch,
                    // WHY: the pointer traces copied text to its own last look, which this must not replace.
                    eyes: Box::new(move || {
                        crate::worker_gateway::pointer::control_client(eyes.clone())
                    }),
                    clipboard: lattice_computer::clipboard::system(),
                },
            ))
        };
        let native_runtime = Arc::new(super::runtime_api::NativeRuntime::new(
            Arc::clone(&auth),
            data_dir.clone(),
            client.clone(),
            Arc::new(|| None),
            Arc::new(|| false),
        ));
        kept_prompts.serve(&native_runtime);
        super::runtime_api::RuntimeRoutes::serve(&seam, &native_runtime);
        let loop_config = loop_config.with_seam(seam.clone()).with_completion(
            super::agent_inference::RuntimeCompletion::shared(&native_runtime.models, &data_dir),
        );

        Ok(Self {
            static_dir: resolve_static_root(config.static_dir()),
            brain_dir: lattice_agent::tools::vault::default_brain_dir(),
            agent_root: agent_root.to_path_buf(),
            config,
            store,
            graph,
            answers,
            auth,
            seam,
            client,
            signing: Arc::new(super::vault::signing::Signing::new(&data_dir)),
            backups: Arc::default(),
            data_dir,
            workspace,
            workspace_state,
            resolver,
            governance,
            workflow_designer,
            devices,
            observation,
            hooks,
            agent_changes,
            loop_config,
            pointer,
            local_approvals: lattice_ingest::local_files_api::LocalApprovals::new(),
            retrieval_models,
            text_models,
            native_runtime,
            kept_prompts,
            chat_coverage: Arc::default(),
            publication: Arc::default(),
            workspace_writer: shared_writer,
        })
    }

    pub fn with_native_runtime(mut self, runtime: Arc<super::runtime_api::NativeRuntime>) -> Self {
        self.loop_config =
            self.loop_config
                .with_completion(super::agent_inference::RuntimeCompletion::shared(
                    &runtime.models,
                    &self.data_dir,
                ));
        self.kept_prompts.serve(&runtime);
        super::runtime_api::RuntimeRoutes::serve(&self.seam, &runtime);
        self.native_runtime = runtime;
        self
    }

    pub fn graph_stats(&self) -> Arc<dyn Fn() -> Result<serde_json::Value, String> + Send + Sync> {
        let store = Arc::clone(&self.store);
        Arc::new(move || probe_store_graph_stats(&store))
    }
}

pub fn probe_store_graph_stats(store: &Store) -> Result<serde_json::Value, String> {
    store
        .with_read_conn(probe_conn_graph_stats)
        .map_err(|err| format!("unavailable: {err}"))
}

fn probe_conn_graph_stats(
    conn: &rusqlite::Connection,
) -> Result<serde_json::Value, lattice_base::store::CoreError> {
    let table_or_view_exists = |name: &str| -> Result<bool, rusqlite::Error> {
        conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM sqlite_master
                WHERE type IN ('table', 'view') AND name = ?1
            )",
            [name],
            |row| row.get(0),
        )
    };
    let count_existing = |table: &str| -> Result<i64, rusqlite::Error> {
        match table {
            "nodes" => conn.query_row("SELECT COUNT(*) FROM nodes", [], |row| row.get(0)),
            "edges" => conn.query_row("SELECT COUNT(*) FROM edges", [], |row| row.get(0)),
            _ => unreachable!("unsupported graph table probe"),
        }
    };

    let has_nodes = table_or_view_exists("nodes")?;
    let has_edges = table_or_view_exists("edges")?;
    let total_nodes = if has_nodes {
        count_existing("nodes")?
    } else {
        0
    };
    let total_edges = if has_edges {
        count_existing("edges")?
    } else {
        0
    };
    let schema_initialized = has_nodes && has_edges;
    Ok(serde_json::json!({
        "status": if schema_initialized { "ok" } else { "empty" },
        "schema_initialized": schema_initialized,
        "total_nodes": total_nodes,
        "total_edges": total_edges,
    }))
}

struct SharedStateWriter(Arc<lattice_platform::workspaceos::workspace::WorkspaceOsStore>);

impl SharedStateWriter {
    fn apply(&self, body: &mut dyn FnMut(&mut serde_json::Value)) -> Result<(), String> {
        self.0
            .mutate(|state| {
                body(state);
                Ok(())
            })
            .map_err(|error| error.to_string())
    }
}

impl lattice_search::state::wsos::StateWriter for SharedStateWriter {
    fn mutate(&self, body: &mut dyn FnMut(&mut serde_json::Value)) -> Result<(), String> {
        self.apply(body)
    }

    fn record_event(
        &self,
        area: &str,
        event_type: &str,
        payload: serde_json::Value,
        workspace_id: Option<&str>,
    ) -> Result<(), String> {
        self.0
            .record_timeline_event(area, event_type, payload, workspace_id);
        Ok(())
    }
}

impl lattice_auth::governance::proposals::DocumentWriter for SharedStateWriter {
    fn mutate(&self, body: &mut dyn FnMut(&mut serde_json::Value)) -> Result<(), String> {
        self.apply(body)
    }
}

impl std::fmt::Debug for OneDoorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OneDoorState")
            .field("data_dir", &self.data_dir)
            .field("static_dir", &self.static_dir)
            .field("agent_root", &self.agent_root)
            .field("worker_origin", &self.seam.origin())
            .finish()
    }
}

pub fn resolve_static_root(explicit: Option<&Path>) -> PathBuf {
    let base = base_dir_candidates()
        .into_iter()
        .find(|candidate| candidate.join("static").is_dir())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    lattice_platform::shell::static_ui::resolve_static_dir(explicit, &base, None)
}

fn base_dir_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos) = exe.parent() {
            candidates.push(macos.join("../Resources"));
            candidates.push(macos.join("../Resources/_up_"));
        }
        for ancestor in exe.ancestors().skip(1).take(STATIC_SEARCH_DEPTH) {
            candidates.push(ancestor.to_path_buf());
        }
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_static_dir_replaces_the_whole_chain() {
        let dir = tempfile::tempdir().expect("tempdir");
        let explicit = dir.path().join("assets");
        std::fs::create_dir_all(&explicit).expect("mkdir");
        assert_eq!(resolve_static_root(Some(&explicit)), explicit);
    }

    #[test]
    fn without_an_override_a_path_is_still_named() {
        let resolved = resolve_static_root(None);
        assert!(
            resolved.ends_with("static"),
            "the fallback must still name static/: {resolved:?}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_installed_app_looks_where_its_bundle_keeps_the_pages() {
        assert!(base_dir_candidates()
            .iter()
            .any(|candidate| candidate.ends_with("Resources/_up_")));
    }

    #[test]
    fn the_candidates_start_at_the_working_directory() {
        let candidates = base_dir_candidates();
        assert!(!candidates.is_empty());
        if let Ok(cwd) = std::env::current_dir() {
            assert_eq!(candidates[0], cwd);
        }
    }

    #[test]
    fn the_blob_directory_is_the_one_the_ownership_map_names() {
        assert_eq!(BLOB_DIR, "knowledge_graph_blobs");
    }

    #[test]
    fn graph_stats_distinguishes_empty_store_from_sql_failure() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("knowledge_graph.sqlite");
        let store = Arc::new(Store::open(&db_path).expect("open store"));

        let uninit = probe_store_graph_stats(&store).expect("uninitialized probe");
        assert_eq!(uninit["status"], "empty");
        assert_eq!(uninit["schema_initialized"], false);
        assert_eq!(uninit["total_nodes"], 0);
        assert_eq!(uninit["total_edges"], 0);

        let writer =
            GraphWriter::open(Arc::clone(&store), dir.path().join(BLOB_DIR)).expect("bootstrap");
        let empty = probe_store_graph_stats(&store).expect("empty probe");
        assert_eq!(empty["status"], "ok");
        assert_eq!(empty["schema_initialized"], true);
        assert_eq!(empty["total_nodes"], 0);
        assert_eq!(empty["total_edges"], 0);
        drop(writer);

        let broken_path = dir.path().join("broken_graph.sqlite");
        let broken_store = Store::open(&broken_path).expect("open broken store");
        broken_store
            .with_write_txn(|txn| {
                txn.execute_batch(
                    "CREATE VIEW nodes AS SELECT missing_column FROM nonexistent_backing_table;
                     CREATE TABLE edges (id TEXT PRIMARY KEY);",
                )?;
                Ok(())
            })
            .expect("create broken view");
        let err = probe_store_graph_stats(&broken_store).expect_err("broken SQL must not return 0");
        assert!(
            err.starts_with("unavailable:"),
            "expected unavailable prefix, got: {err}"
        );
    }
}
