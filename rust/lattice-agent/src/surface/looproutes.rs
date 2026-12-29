use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::body::Body;
use axum::extract::{Extension, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::kernel::agentloop::planning::steps_that_need_a_press;
use crate::kernel::agentloop::{RunRequest, Runtime};
use crate::kernel::plan::normalize_plan;
use crate::kernel::procedure::ProcedureBook;
use crate::kernel::runs::{
    approval_deadline, approval_expired_payload, token_matches, token_urlsafe, AgentRunStore,
    PausedRun,
};
use crate::kernel::state::{AgentRunContext, AgentState};
use crate::kernel::trace::epoch_now;
use crate::seam::interruptions::Interruptions;
use crate::surface::bad_request;
use crate::surface::runbody::{finish_payload, pause_payload, ResumeBody, RunBody};
use crate::surface::worker::{CompletionTransport, WorkerClient};
use crate::tools::sandbox::Workspace;
use lattice_harness_api::exec::{ExecContext, Principal, Priority, RunScope, WorkspaceScope};

#[derive(Debug, Clone)]
pub struct LoopConfig {
    pub worker_origin: String,
    pub runs_dir: std::path::PathBuf,
    pub client: Option<lattice_egress::Client>,
    /// The host's own way to its models and its worker, used before `client`.
    pub seam: Option<lattice_egress::worker::WorkerSeamClient>,
    pub proposals: Option<Arc<dyn lattice_auth::governance::proposals::ProposalStore>>,
    pub hooks: Option<Arc<dyn crate::tools::HookSink>>,
    pub external: Option<Arc<dyn crate::tools::ToolCatalog>>,
    pub pointer: Option<Arc<dyn crate::tools::pointer::PointerActuator>>,
    pub formats: Option<Arc<dyn crate::tools::formats::DocumentFormats>>,
    pub sources: Option<Arc<dyn crate::tools::sources::SourceBook>>,
    pub code: Arc<crate::tools::code_index::CodeIndex>,
    pub completion: Option<Arc<dyn CompletionTransport>>,
    /// Stops the runs of a person who interrupts them.
    pub interruptions: Interruptions,
    /// What earlier runs taught, and where finished runs are kept for learning.
    pub procedures: Option<Arc<dyn ProcedureBook>>,
    /// Where the changes of a run are kept so that they can be taken back.
    pub journals: Option<Arc<dyn crate::tools::journal::JournalBook>>,
    /// Where builds and tests of a workspace run. Without it they do not run.
    pub bench: Option<Arc<crate::tools::bench::CodeBench>>,
}

impl LoopConfig {
    pub fn new(worker_origin: impl Into<String>) -> Self {
        Self {
            worker_origin: worker_origin.into(),
            runs_dir: crate::kernel::runs::default_runs_dir(),
            client: None,
            seam: None,
            proposals: None,
            hooks: None,
            external: None,
            pointer: None,
            formats: None,
            sources: None,
            code: Arc::default(),
            completion: None,
            interruptions: Interruptions::default(),
            procedures: None,
            journals: None,
            bench: None,
        }
    }

    pub fn with_seam(mut self, seam: lattice_egress::worker::WorkerSeamClient) -> Self {
        self.seam = Some(seam);
        self
    }

    pub fn with_bench(mut self, bench: Arc<crate::tools::bench::CodeBench>) -> Self {
        self.bench = Some(bench);
        self
    }

    pub fn with_journals(mut self, book: Arc<dyn crate::tools::journal::JournalBook>) -> Self {
        self.journals = Some(book);
        self
    }

    pub fn with_procedures(mut self, book: Arc<dyn ProcedureBook>) -> Self {
        self.procedures = Some(book);
        self
    }

    pub fn with_completion(mut self, completion: Arc<dyn CompletionTransport>) -> Self {
        self.completion = Some(completion);
        self
    }

    pub fn with_pointer(
        mut self,
        pointer: Arc<dyn crate::tools::pointer::PointerActuator>,
    ) -> Self {
        self.pointer = Some(pointer);
        self
    }

    pub fn with_formats(
        mut self,
        formats: Arc<dyn crate::tools::formats::DocumentFormats>,
    ) -> Self {
        self.formats = Some(formats);
        self
    }

    pub fn with_sources(mut self, sources: Arc<dyn crate::tools::sources::SourceBook>) -> Self {
        self.sources = Some(sources);
        self
    }

    pub fn with_proposals(
        mut self,
        store: Arc<dyn lattice_auth::governance::proposals::ProposalStore>,
    ) -> Self {
        self.proposals = Some(store);
        self
    }

    pub fn with_hooks(mut self, sink: Arc<dyn crate::tools::HookSink>) -> Self {
        self.hooks = Some(sink);
        self
    }

    pub fn with_catalog(mut self, catalog: Arc<dyn crate::tools::ToolCatalog>) -> Self {
        self.external = Some(catalog);
        self
    }

    pub fn worker(&self) -> WorkerClient {
        let worker = match (&self.seam, &self.client) {
            (Some(seam), _) => WorkerClient::with_seam(seam.clone()),
            (None, Some(client)) => WorkerClient::with_client(&self.worker_origin, client.clone()),
            (None, None) => WorkerClient::new(&self.worker_origin),
        };
        match &self.completion {
            Some(completion) => worker.with_direct_completion(Arc::clone(completion)),
            None => worker,
        }
    }

    pub fn worker_within(&self, exec: ExecContext) -> WorkerClient {
        self.worker().within(exec)
    }
}

pub fn body_run_scope(
    run_id: impl Into<String>,
    user_email: Option<&str>,
    role: Option<&str>,
    workspace_id: Option<&str>,
) -> RunScope {
    let present = |value: Option<&str>| {
        value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let principal = match present(user_email) {
        Some(subject) => Principal {
            subject,
            role: present(role).unwrap_or_else(|| "user".into()),
            local_user: false,
        },
        None => Principal::local_owner(),
    };
    RunScope::new(
        run_id,
        "agent.run",
        principal,
        WorkspaceScope {
            workspace_id: present(workspace_id).unwrap_or_else(|| "personal".into()),
            root: None,
        },
    )
}

fn run_exec(exec: Option<ExecContext>, body: &RunBody) -> ExecContext {
    exec.unwrap_or_else(|| {
        let run_id = token_urlsafe(12)
            .map(|token| format!("agent-{token}"))
            .unwrap_or_else(|_| format!("agent-{}", lattice_base::runtime::now_ms()));
        body_run_scope(
            run_id,
            body.user_email.as_deref(),
            body.user_role.as_deref(),
            body.workspace_id.as_deref(),
        )
        .bind(None, Priority::Agent)
    })
}

pub type ScopeAuthorizer =
    Arc<dyn Fn(Option<&str>, Option<&str>) -> Result<bool, String> + Send + Sync>;

pub struct LoopState {
    workspace: Workspace,
    config: LoopConfig,
    store: AgentRunStore,
    isolate_per_user: bool,
    authorizer: Option<ScopeAuthorizer>,
}

impl std::fmt::Debug for LoopState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LoopState")
            .field("workspace", &self.workspace)
            .field("isolate_per_user", &self.isolate_per_user)
            .field("has_authorizer", &self.authorizer.is_some())
            .finish()
    }
}

impl LoopState {
    pub fn new(workspace: Workspace, config: LoopConfig) -> Self {
        let store = AgentRunStore::new(config.runs_dir.clone());
        store.sweep_expired(None);
        Self {
            workspace,
            config,
            store,
            isolate_per_user: false,
            authorizer: None,
        }
    }

    pub fn isolated(base_workspace: Workspace, config: LoopConfig) -> Self {
        let mut state = Self::new(base_workspace, config);
        state.isolate_per_user = true;
        state
    }

    pub fn with_authorizer(mut self, authorizer: ScopeAuthorizer) -> Self {
        self.authorizer = Some(authorizer);
        self
    }

    pub fn store(&self) -> &AgentRunStore {
        &self.store
    }

    fn resolve_workspace_for(&self, body: &RunBody) -> Result<Workspace, (StatusCode, Value)> {
        if !self.isolate_per_user {
            return Ok(self.workspace.clone());
        }
        let shared = crate::tools::sandbox::is_shared_workspace_id(body.workspace_id.as_deref());
        let shared_authorized = if shared {
            match &self.authorizer {
                Some(auth) => auth(body.user_email.as_deref(), body.workspace_id.as_deref())
                    .map_err(|msg| {
                        (
                            StatusCode::FORBIDDEN,
                            json!({"error": "workspace_access_denied", "detail": msg}),
                        )
                    })?,
                None => false,
            }
        } else {
            false
        };
        if shared && !shared_authorized {
            return Err((
                StatusCode::FORBIDDEN,
                json!({
                    "error": "workspace_access_denied",
                    "detail": "shared workspace access denied",
                }),
            ));
        }
        let spec = crate::tools::sandbox::IsolatedRootSpec {
            base_root: self.workspace.root().to_path_buf(),
            user_id: body.user_email.clone(),
            tenant_id: body.tenant_id.clone(),
            workspace_id: body.workspace_id.clone(),
            shared_authorized,
            require_user_isolation: true,
        };
        Workspace::for_isolated_scope(&spec).map_err(|err| {
            (
                StatusCode::FORBIDDEN,
                json!({
                    "error": "workspace_isolation_error",
                    "detail": err.message,
                }),
            )
        })
    }

    async fn worker_for(
        &self,
        body: &RunBody,
        exec: ExecContext,
    ) -> Result<WorkerClient, Box<Response>> {
        let models = [
            body.planning_model.as_deref(),
            body.executing_model.as_deref(),
            body.reviewing_model.as_deref(),
        ];
        let blocked = |error: crate::seam::worker::WorkerError| {
            let body = json!({"code":"external_model_blocked","detail":error.0});
            Box::new((StatusCode::FORBIDDEN, Json(body)).into_response())
        };
        let Some(transport) = self.config.completion.as_ref() else {
            return Ok(self.config.worker_within(exec));
        };
        let scoped = transport
            .for_run(&exec, &models, body.network_mode.as_deref())
            .map_err(blocked)?;
        let mut worker = self.config.worker_within(exec);
        if let Some(transport) = scoped {
            worker = worker.with_direct_completion(transport);
        }
        worker.check_fallback(&models).await.map_err(blocked)?;
        Ok(worker)
    }

    fn deps_for(&self, body: &RunBody) -> crate::kernel::agentloop::LoopDeps {
        self.deps_with_workspace(body, self.workspace.clone(), self.config.worker())
    }

    fn deps_with_workspace(
        &self,
        body: &RunBody,
        workspace: Workspace,
        worker: WorkerClient,
    ) -> crate::kernel::agentloop::LoopDeps {
        let journal = self.config.journals.as_ref().map(|book| {
            book.open(crate::tools::journal::RunIdentity {
                user_email: body.user_email.clone(),
                workspace_id: body.workspace_id.clone(),
                request: body.message.clone(),
                root: workspace.root().to_path_buf(),
            })
        });
        let workspace = workspace.with_journal(journal);
        let ticket = self.config.interruptions.ticket(body.user_email.as_deref());
        let worker = worker.interruptible(ticket);
        let mut deps = body.to_deps_with_ports(
            worker,
            workspace,
            crate::surface::runbody::Ports {
                hooks: self.config.hooks.clone(),
                external: self.config.external.clone(),
                pointer: self.config.pointer.clone(),
                formats: self.config.formats.clone(),
                sources: self.config.sources.clone(),
                code: Arc::clone(&self.config.code),
                procedures: self.config.procedures.clone(),
                bench: self.config.bench.clone(),
            },
        );
        if let Some(store) = &self.config.proposals {
            deps.proposals = Arc::clone(store);
        }
        deps
    }
}

pub fn loop_router(workspace: Workspace, config: LoopConfig) -> Router {
    Router::new()
        .route("/rust/agent/run", post(run))
        .route("/rust/agent/resume", post(resume))
        .route("/rust/agent/approvals", get(approvals))
        .with_state(Arc::new(LoopState::new(workspace, config)))
}

pub fn loop_router_isolated(
    base_workspace: Workspace,
    config: LoopConfig,
    authorizer: Option<ScopeAuthorizer>,
) -> Router {
    let mut state = LoopState::isolated(base_workspace, config);
    if let Some(auth) = authorizer {
        state = state.with_authorizer(auth);
    }
    Router::new()
        .route("/rust/agent/run", post(run))
        .route("/rust/agent/resume", post(resume))
        .route("/rust/agent/approvals", get(approvals))
        .with_state(Arc::new(state))
}

fn refuse(status: StatusCode, detail: Value) -> Response {
    (status, Json(json!({"detail": detail}))).into_response()
}

enum Outcome {
    Finished(AgentRunContext, Vec<Value>, Workspace),
    Paused(AgentRunContext, Value),
    Unreachable(String, Value),
    Denied(StatusCode, Value),
}

async fn drive(
    state: &Arc<LoopState>,
    body: &RunBody,
    request: &RunRequest,
    worker: WorkerClient,
    stream: Option<(mpsc::Sender<String>, Arc<std::sync::atomic::AtomicU64>)>,
) -> Outcome {
    let workspace = match state.resolve_workspace_for(body) {
        Ok(ws) => ws,
        Err((status, detail)) => return Outcome::Denied(status, detail),
    };
    let deps = state.deps_with_workspace(body, workspace.clone(), worker);
    let mut runtime = Runtime::new(deps);
    if let Some((sender, dropped)) = &stream {
        let steps = sender.clone();
        let dropped = dropped.clone();
        runtime = runtime
            .with_stream(sender.clone())
            .with_observer(Box::new(move |event| {
                let frame = format!("event: agent_step\ndata: {event}\n\n");
                if matches!(
                    steps.try_send(frame),
                    Err(mpsc::error::TrySendError::Full(_))
                ) {
                    dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }));
    }
    let mut ctx = AgentRunContext::new();
    ctx.executing_model = body.executing_model.clone();
    ctx.reviewing_model = body.reviewing_model.clone();
    ctx.project_context = request.project_context.clone();
    ctx.permission_mode = body.permission_mode.clone();
    ctx.state = AgentState::Planning;
    ctx.state_history.push(ctx.state.as_str().to_string());

    let plan = runtime.plan(&mut ctx, request).await;
    set_dropped_steps(&mut ctx, stream.as_ref());
    if let Err(error) = plan {
        return Outcome::Unreachable(error.0, ctx.trace.summary());
    }
    let requirements = runtime.approval_requirements(&ctx, request);
    if body.human_in_loop || requirements["requires_approval"] == json!(true) {
        return Outcome::Paused(ctx, requirements);
    }
    runtime.approve(&mut ctx, request, false);
    let outcome = runtime.run_to_completion(&mut ctx, request).await;
    set_dropped_steps(&mut ctx, stream.as_ref());
    match outcome {
        Ok(()) => {
            runtime.remember_run(&ctx, request).await;
            Outcome::Finished(ctx, runtime.audit, workspace)
        }
        Err(error) => Outcome::Unreachable(error.0, ctx.trace.summary()),
    }
}

fn set_dropped_steps(
    ctx: &mut AgentRunContext,
    stream: Option<&(mpsc::Sender<String>, Arc<std::sync::atomic::AtomicU64>)>,
) {
    if let Some((_, dropped)) = stream {
        ctx.trace.dropped_agent_steps = dropped.load(std::sync::atomic::Ordering::Relaxed);
    }
}

fn pause(
    state: &Arc<LoopState>,
    body: &RunBody,
    ctx: &mut AgentRunContext,
    requirements: &Value,
) -> Response {
    let (Ok(run_id), Ok(token)) = (token_urlsafe(16), token_urlsafe(32)) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "no_randomness",
                        "detail": "cannot mint an approval token on this host"})),
        )
            .into_response();
    };
    let (expires_epoch, expires_at) = approval_deadline();
    ctx.state_history
        .push(AgentState::WaitingApproval.as_str().to_string());
    if !state.store.save(
        &PausedRun {
            run_id: &run_id,
            user: body.user_email.as_deref().unwrap_or(""),
            language_hint: &body.language_hint,
            token: &token,
            expires_epoch,
            expires_at: &expires_at,
            legacy_context: body.human_in_loop,
            request: serde_json::to_value(body).unwrap_or(Value::Null),
        },
        ctx,
    ) {
        return refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!(crate::kernel::agentloop::localized_run_message(
                "agent.approval_checkpoint_failed",
                &body.language_hint,
            )),
        );
    }

    Json(pause_payload(
        ctx,
        body,
        requirements,
        &run_id,
        &token,
        &expires_at,
    ))
    .into_response()
}

async fn run(
    State(state): State<Arc<LoopState>>,
    exec: Option<Extension<ExecContext>>,
    Json(raw): Json<Value>,
) -> Response {
    let body: RunBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(err) => return bad_request(format!("could not read the run request: {err}")),
    };
    if body.message.trim().is_empty() {
        return bad_request("message is required");
    }
    let request = body.to_request();
    let exec = run_exec(exec.map(|Extension(exec)| exec), &body);
    let worker = match state.worker_for(&body, exec).await {
        Ok(worker) => worker,
        Err(response) => return *response,
    };
    if !body.stream {
        return match drive(&state, &body, &request, worker, None).await {
            Outcome::Finished(ctx, audit, workspace) => Json(finish_payload(
                &ctx,
                &body,
                &workspace,
                &state.deps_for(&body).file_create_actions,
                &audit,
            ))
            .into_response(),
            Outcome::Paused(mut ctx, requirements) => pause(&state, &body, &mut ctx, &requirements),
            Outcome::Unreachable(detail, _) => refuse(StatusCode::BAD_GATEWAY, json!(detail)),
            Outcome::Denied(status, detail) => refuse(status, detail),
        };
    }

    let (sender, receiver) = mpsc::channel::<String>(256);
    let dropped = Arc::new(std::sync::atomic::AtomicU64::new(0));
    lattice_base::resource::tasks::spawn(
        "agent.loop_stream",
        lattice_base::resource::WorkClass::Interactive,
        async move {
            let payload = match drive(
                &state,
                &body,
                &request,
                worker,
                Some((sender.clone(), dropped)),
            )
            .await
            {
                Outcome::Finished(ctx, audit, workspace) => {
                    let deps = state.deps_for(&body);
                    finish_payload(&ctx, &body, &workspace, &deps.file_create_actions, &audit)
                }
                Outcome::Paused(mut ctx, requirements) => {
                    let response = pause(&state, &body, &mut ctx, &requirements);
                    body_json(response).await
                }
                Outcome::Unreachable(detail, summary) => json!({"error": detail, "loop": summary}),
                Outcome::Denied(_status, detail) => json!({"error": detail}),
            };
            let answer = payload
                .get("response")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            for frame in [
                json!({"chunk": answer, "agent": payload.clone()}),
                json!({"chunk": "", "agent": payload}),
            ] {
                let _ = sender
                    .send(format!(
                        "data: {}\n\n",
                        serde_json::to_string(&frame).unwrap_or_default()
                    ))
                    .await;
            }
            let _ = sender.send("data: [DONE]\n\n".to_string()).await;
        },
    );

    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("X-Routed-To", "rust-agent")
        .body(Body::from_stream(FrameStream::new(receiver)))
        .unwrap_or_else(|err| bad_request(format!("cannot open the stream: {err}")))
}

struct FrameStream {
    receiver: mpsc::Receiver<String>,
    heartbeat: tokio::time::Interval,
}

impl FrameStream {
    fn new(receiver: mpsc::Receiver<String>) -> Self {
        let period = std::time::Duration::from_secs(15);
        let mut heartbeat = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Self {
            receiver,
            heartbeat,
        }
    }
}

impl futures_core::Stream for FrameStream {
    type Item = Result<String, Infallible>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.receiver.poll_recv(context) {
            Poll::Ready(frame) => Poll::Ready(frame.map(Ok)),
            Poll::Pending => self
                .heartbeat
                .poll_tick(context)
                .map(|_| Some(Ok(": keepalive\n\n".into()))),
        }
    }
}

async fn body_json(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn run_not_found() -> Response {
    refuse(
        StatusCode::NOT_FOUND,
        json!("Agent run not found. It may have expired — start a new request."),
    )
}

fn consume_approval(store: &AgentRunStore, run_id: &str) -> Result<(), Box<Response>> {
    store.delete(run_id).map_err(|error| {
        Box::new(match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::WouldBlock => run_not_found(),
            _ => refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!("Could not remove the pending approval."),
            ),
        })
    })
}

async fn resume(
    State(state): State<Arc<LoopState>>,
    exec: Option<Extension<ExecContext>>,
    Json(raw): Json<Value>,
) -> Response {
    let body: ResumeBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(err) => return bad_request(format!("could not read the resume request: {err}")),
    };
    let run_id = body.run_id.clone().unwrap_or_default();
    let Some(record) = state.store.load(&run_id) else {
        return run_not_found();
    };
    let mut stored_request: RunBody = match serde_json::from_value(record["req"].clone()) {
        Ok(request) => request,
        Err(_) => return run_not_found(),
    };
    let owner = record["user"].as_str().unwrap_or_default();
    if !owner.is_empty() && body.user_email.as_deref().unwrap_or_default() != owner {
        return refuse(
            StatusCode::FORBIDDEN,
            json!("Agent run belongs to another user."),
        );
    }
    let expires = record["expires_epoch"].as_f64().unwrap_or(0.0);
    let expired = || {
        refuse(
            StatusCode::GONE,
            approval_expired_payload(&stored_request.message),
        )
    };
    if epoch_now() >= expires {
        return match consume_approval(&state.store, &run_id) {
            Ok(()) => expired(),
            Err(response) => *response,
        };
    }
    if !token_matches(
        record["token_hash"].as_str().unwrap_or_default(),
        body.approval_token.as_deref().unwrap_or_default(),
    ) {
        return refuse(
            StatusCode::FORBIDDEN,
            json!("Invalid approval token for this run."),
        );
    }
    if body.by_voice && body.is_approved() {
        let paused = AgentRunContext::restore(&record["ctx"]);
        let policies = stored_request.policies.clone().unwrap_or_default();
        let steps = steps_that_need_a_press(&policies, &paused);
        if !steps.is_empty() || body.plan_edit().is_some() {
            return refuse(
                StatusCode::CONFLICT,
                json!({"error": "needs_press", "steps": steps}),
            );
        }
    }
    if !body.is_approved() {
        if let Err(response) = consume_approval(&state.store, &run_id) {
            return *response;
        }
        return Json(json!({
            "status": "cancelled",
            "run_id": run_id,
            "response": "사용자가 계획을 취소했습니다.",
        }))
        .into_response();
    }

    stored_request.executing_model = body
        .executing_model
        .clone()
        .or(stored_request.executing_model);
    stored_request.reviewing_model = body
        .reviewing_model
        .clone()
        .or(stored_request.reviewing_model);
    let workspace = match state.resolve_workspace_for(&stored_request) {
        Ok(ws) => ws,
        Err((status, detail)) => return refuse(status, detail),
    };
    let request = stored_request.to_request();
    let exec = run_exec(exec.map(|Extension(exec)| exec), &stored_request);
    let worker = match state.worker_for(&stored_request, exec).await {
        Ok(worker) => worker,
        Err(response) => return *response,
    };
    if let Err(response) = consume_approval(&state.store, &run_id) {
        return *response;
    }
    if epoch_now() >= expires {
        return expired();
    }
    let deps = state.deps_with_workspace(&stored_request, workspace.clone(), worker);
    let file_create_actions = deps.file_create_actions.clone();
    let mut runtime = Runtime::new(deps);
    let mut ctx = AgentRunContext::restore(&record["ctx"]);
    if let Some(edit) = body.plan_edit() {
        let (plan, fixes) = normalize_plan(edit, &request.message);
        ctx.plan = plan;
        let mut step = json!({
            "state": AgentState::WaitingApproval.as_str(),
            "edited_plan": true,
        });
        if !fixes.is_empty() {
            step["plan_fixes"] = json!(fixes);
        }
        ctx.transcript.push(step);
    }
    ctx.executing_model = request.executing_model.clone();
    ctx.reviewing_model = request.reviewing_model.clone();
    ctx.approved_by_voice = body.by_voice;
    runtime.approve(&mut ctx, &request, true);
    match runtime.run_to_completion(&mut ctx, &request).await {
        Ok(()) => {
            runtime.remember_run(&ctx, &request).await;
            Json(finish_payload(
                &ctx,
                &stored_request,
                &workspace,
                &file_create_actions,
                &runtime.audit,
            ))
            .into_response()
        }
        Err(error) => refuse(StatusCode::BAD_GATEWAY, json!(error.0)),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ApprovalsQuery {
    #[serde(default)]
    user: Option<String>,
}

async fn approvals(
    State(state): State<Arc<LoopState>>,
    Query(query): Query<ApprovalsQuery>,
) -> Response {
    if state.isolate_per_user
        && query
            .user
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        return Json(json!({"pending": []})).into_response();
    }
    Json(json!({"pending": state.store.pending_summaries(query.user.as_deref())})).into_response()
}

#[cfg(test)]
#[path = "looproutes_tests.rs"]
mod tests;
