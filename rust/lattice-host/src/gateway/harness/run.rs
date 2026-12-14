use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Extension, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use lattice_agent::tools::CallScope;
use lattice_auth::governance::policy::DefaultPolicyEngine;
use lattice_harness::orchestrator::{
    Orchestrator, OrchestratorConfig, OrchestratorDeps, RunOutcome, TaskRequest,
};
use lattice_harness::runtime::CancelToken;
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::eval::{TrajectoryRecord, TrajectorySink};
use lattice_harness_api::exec::{ExecContext, Principal, Priority, RunScope, WorkspaceScope};
use lattice_harness_api::ids::SessionId;
use lattice_harness_api::model::{ModelRouter, TaskKind};
use lattice_harness_api::retrieval::CodeGraph;
use lattice_harness_api::security::{ApprovalBroker, AutonomyMode, PolicyEngine};
use lattice_harness_api::{ActionCode, ActionableError, HarnessResult};
use lattice_ipc::ProposalApprovalBroker;
use lattice_sandbox::{FileSpool, SandboxConfig};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use super::actionable::respond_as;
use super::models::cloud_hosts;
use super::registry::{HarnessRegistry, RegistryContext};
use super::summary::{loop_summary, outcome_json};
use super::verifier::ModelVerifier;
use super::HarnessRuntime;

pub const MAX_STEPS: u32 = 64;

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RunBody {
    #[serde(default)]
    pub task: String,
    #[serde(default)]
    pub autonomy: Option<String>,
    #[serde(default)]
    pub allow_cloud: bool,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default)]
    pub max_steps: Option<u32>,
    #[serde(default)]
    pub focus_files: Vec<String>,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub task_kind: Option<TaskKind>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RunCaller {
    pub email: String,
    pub role: String,
    pub workspace_id: Option<String>,
    pub viewer: Option<String>,
    pub request: Option<ExecContext>,
}

impl RunCaller {
    pub fn run_scope(&self, run_id: impl Into<String>, workspace_root: &str) -> RunScope {
        let principal = if self.email.is_empty() {
            Principal::local_owner()
        } else {
            Principal {
                subject: self.email.clone(),
                role: self.role.clone(),
                local_user: false,
            }
        };
        RunScope::new(
            run_id,
            "harness.run",
            principal,
            WorkspaceScope {
                workspace_id: self
                    .workspace_id
                    .clone()
                    .unwrap_or_else(|| "personal".into()),
                root: Some(workspace_root.to_string()),
            },
        )
    }

    pub fn bind(&self, run_id: impl Into<String>, workspace_root: &str) -> ExecContext {
        self.run_scope(run_id, workspace_root)
            .bind(self.request.as_ref(), Priority::Agent)
    }
}

pub fn refuse(status: StatusCode, error: &str, detail: impl Into<String>) -> Response {
    let actionable = ActionableError::new(ActionCode::from_legacy(error)).with_detail(detail);
    respond_as(status, error, actionable)
}

pub fn parse_autonomy(raw: Option<&str>) -> Option<AutonomyMode> {
    match raw.map(str::trim).unwrap_or("strict") {
        "" | "strict" => Some(AutonomyMode::Strict),
        "trusted" => Some(AutonomyMode::Trusted),
        "bypass" => Some(AutonomyMode::Bypass),
        _ => None,
    }
}

pub struct ChannelSink {
    sender: mpsc::Sender<TrajectoryRecord>,
}

impl TrajectorySink for ChannelSink {
    fn record(&self, record: TrajectoryRecord) {
        let _ = self.sender.try_send(record);
    }
}

pub struct TeeSink {
    sinks: Vec<Arc<dyn TrajectorySink>>,
}

impl TrajectorySink for TeeSink {
    fn record(&self, record: TrajectoryRecord) {
        if let Some((last, rest)) = self.sinks.split_last() {
            for sink in rest {
                sink.record(record.clone());
            }
            last.record(record);
        }
    }
}

pub struct RunPlan {
    pub deps: OrchestratorDeps,
    pub config: OrchestratorConfig,
    pub request: TaskRequest,
    pub exec: ExecContext,
}

fn run_policy(runtime: &HarnessRuntime, allow_cloud: bool) -> Arc<dyn PolicyEngine> {
    if !allow_cloud {
        return runtime.policy();
    }
    let mut config = runtime.settings().policy_config();
    config.cloud_allowed = true;
    config.egress_hosts = cloud_hosts(runtime.data_dir());
    Arc::new(DefaultPolicyEngine::new(config))
}

pub fn plan_run(
    runtime: &HarnessRuntime,
    router: Arc<dyn ModelRouter>,
    caller: &RunCaller,
    body: &RunBody,
    autonomy: AutonomyMode,
    sink: Arc<dyn TrajectorySink>,
) -> HarnessResult<RunPlan> {
    let settings = runtime.settings();
    let email = caller.email.as_str();
    let role = caller.role.as_str();
    let mut broker = ProposalApprovalBroker::new(runtime.proposals());
    if !email.is_empty() {
        broker = broker.with_user_email(email);
    }
    let approvals: Arc<dyn ApprovalBroker> = Arc::new(broker);
    let run_id = lattice_agent::kernel::runs::token_urlsafe(12)
        .map(|token| format!("harness-{token}"))
        .unwrap_or_else(|_| format!("harness-{}", lattice_base::runtime::now_ms()));
    let workspace_root = settings.workspace_root.to_string_lossy().into_owned();
    let exec = caller.bind(run_id, &workspace_root);
    let exec = exec.with_inference(Arc::new(
        lattice_harness::model_gateway::InferenceGateway::new(Arc::clone(&router)),
    ));
    let worker = runtime.worker().clone().within(exec.clone());
    let registry = HarnessRegistry::build_with_worker(
        runtime,
        &RegistryContext {
            scope: CallScope {
                user_email: (!email.is_empty()).then(|| email.to_string()),
                workspace_id: caller.workspace_id.clone(),
            },
            role: (!role.is_empty()).then(|| role.to_string()),
            approvals: Some(Arc::clone(&approvals)),
            autonomy,
        },
        worker,
    )?;
    let policy = run_policy(runtime, body.allow_cloud);
    let mut deps = OrchestratorDeps::new(Arc::clone(&router), Arc::new(registry), policy);
    deps.approvals = Some(approvals);
    let code_graph = runtime.code_graph();
    let graph: Arc<dyn CodeGraph> = code_graph.clone();
    let models = runtime.retrieval_models().loaded();
    deps.retriever = Some(Arc::new(models.retriever(&settings.data_dir, Some(graph))));
    deps.code_graph = Some(code_graph);
    if let Some(memory) = runtime.memory() {
        deps.memory = Some(memory);
    }
    let mut sinks: Vec<Arc<dyn TrajectorySink>> = Vec::new();
    if let Some(jsonl) = runtime.trajectories() {
        sinks.push(jsonl);
    }
    sinks.push(sink);
    deps.trajectory = Some(Arc::new(TeeSink { sinks }));
    deps.spool = Some(Arc::new(FileSpool::new(&SandboxConfig::new(
        &settings.data_dir,
    ))));
    deps.slots = Some(runtime.slots());
    deps.verifier = Some(Arc::new(
        ModelVerifier::new(router, body.allow_cloud, body.sensitive).within(exec.clone()),
    ));
    let mut config = runtime.orchestrator_config().clone();
    config.autonomy = autonomy;
    config.allow_cloud = body.allow_cloud;
    if let Some(steps) = body.max_steps {
        config.max_steps = steps.clamp(1, MAX_STEPS);
    }
    let mut request = TaskRequest::new(exec.ids().run_id.clone(), body.task.trim());
    request.session = body
        .session
        .as_deref()
        .map(str::trim)
        .filter(|session| !session.is_empty())
        .map(SessionId::new);
    request.task_kind = body.task_kind.unwrap_or(TaskKind::Execute);
    request.workspace_root = Some(workspace_root);
    request.workspace_id = caller.workspace_id.clone();
    request.viewer = caller.viewer.clone();
    request.focus_files = body.focus_files.clone();
    request.sensitive = body.sensitive;
    Ok(RunPlan {
        deps,
        config,
        request,
        exec,
    })
}

pub fn frame(event: &str, payload: &Value) -> String {
    format!(
        "event: {event}\ndata: {}\n\n",
        serde_json::to_string(payload).unwrap_or_default()
    )
}

pub fn final_payload(records: &[TrajectoryRecord], outcome: HarnessResult<RunOutcome>) -> Value {
    match outcome {
        Ok(outcome) => json!({
            "outcome": outcome_json(&outcome),
            "loop": loop_summary(records, Some(&outcome)),
        }),
        Err(error) => json!({
            "error": error.to_string(),
            "loop": loop_summary(records, None),
        }),
    }
}

async fn send_frame(
    frames: &mpsc::Sender<String>,
    message: String,
    exec: &ExecContext,
    stopped: impl Fn() -> bool,
) -> bool {
    let reserve = frames.reserve();
    tokio::pin!(reserve);
    loop {
        tokio::select! {
            biased;
            slot = &mut reserve => {
                if let Ok(slot) = slot {
                    slot.send(message);
                    return true;
                }
                return false;
            }
            _ = exec.cancelled() => return false,
            _ = tokio::time::sleep(Duration::from_millis(200)) => {
                if stopped() || exec.check().is_err() {
                    return false;
                }
            }
        }
    }
}

async fn stream_run(
    runtime: Arc<HarnessRuntime>,
    plan: RunPlan,
    mut records: mpsc::Receiver<TrajectoryRecord>,
    frames: mpsc::Sender<String>,
) {
    let cancel = CancelToken::new();
    let exec = plan.exec;
    let orchestrator = Orchestrator::new(plan.deps, plan.config).within(exec.clone());
    let request = plan.request;
    let run_cancel = cancel.clone();
    let mut handle = lattice_base::resource::tasks::spawn("harness.run", async move {
        orchestrator.run(request, run_cancel).await
    });
    let mut collected: Vec<TrajectoryRecord> = Vec::new();
    let mut watch = tokio::time::interval(Duration::from_millis(200));
    let stopped = || runtime.kill_switch().engaged();
    let outcome = loop {
        tokio::select! {
            Some(record) = records.recv() => {
                let payload = serde_json::to_value(&record).unwrap_or(Value::Null);
                collected.push(record);
                if !send_frame(&frames, frame("trajectory", &payload), &exec, stopped).await {
                    exec.cancel();
                    cancel.cancel();
                }
            }
            joined = &mut handle => {
                break joined.unwrap_or_else(|error| {
                    Err(lattice_harness_api::HarnessError::internal(format!("harness run task: {error}")))
                });
            }
            _ = watch.tick() => {
                if runtime.kill_switch().engaged() || exec.check().is_err() || frames.is_closed() {
                    exec.cancel();
                    cancel.cancel();
                }
            }
        }
    };
    while let Ok(record) = records.try_recv() {
        let payload = serde_json::to_value(&record).unwrap_or(Value::Null);
        collected.push(record);
        if !send_frame(&frames, frame("trajectory", &payload), &exec, stopped).await {
            return;
        }
    }
    let payload = final_payload(&collected, outcome);
    if send_frame(&frames, frame("outcome", &payload), &exec, stopped).await {
        send_frame(&frames, "data: [DONE]\n\n".to_string(), &exec, stopped).await;
    }
}

pub async fn run(
    State(runtime): State<Arc<HarnessRuntime>>,
    request: Option<Extension<ExecContext>>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Response {
    let identity = match runtime.auth().require_user(&headers) {
        Ok(identity) => identity,
        Err(response) => return response,
    };
    let body: RunBody = match serde_json::from_value(raw) {
        Ok(body) => body,
        Err(error) => {
            return refuse(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                error.to_string(),
            )
        }
    };
    if body.task.trim().is_empty() {
        return refuse(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "task is required",
        );
    }
    let Some(autonomy) = parse_autonomy(body.autonomy.as_deref()) else {
        return refuse(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "autonomy must be strict, trusted or bypass",
        );
    };
    if autonomy == AutonomyMode::Bypass && runtime.auth().require_admin(&headers).is_err() {
        return refuse(
            StatusCode::FORBIDDEN,
            "admin_required",
            "bypass autonomy needs an administrator",
        );
    }
    if runtime.kill_switch().engaged() {
        return refuse(
            StatusCode::CONFLICT,
            "kill_switch_engaged",
            runtime.kill_switch().reason().unwrap_or_default(),
        );
    }
    let Some(router) = runtime.router() else {
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "no_model_backend",
            "no harness model lane is configured (agent LLM endpoint or cloud provider)",
        );
    };
    runtime.retrieval_models().current().await;
    let (record_tx, record_rx) = mpsc::channel(256);
    let sink: Arc<dyn TrajectorySink> = Arc::new(ChannelSink { sender: record_tx });
    let workspace_id = match lattice_auth::resolve_workspace_scope(
        &headers,
        None,
        body.workspace_id.as_deref(),
        &identity.email,
        runtime.resolver(),
        lattice_auth::ScopeMode::Read,
        false,
    ) {
        Ok(workspace) => workspace,
        Err(response) => return response,
    };
    let caller = RunCaller {
        email: identity.email.clone(),
        role: identity.role.clone(),
        workspace_id,
        viewer: runtime.auth().graph_viewer(&identity.email),
        request: request.map(|Extension(request)| request),
    };
    let plan = match plan_run(&runtime, router, &caller, &body, autonomy, sink) {
        Ok(plan) => plan,
        Err(error) => {
            return refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "harness_unavailable",
                error.to_string(),
            )
        }
    };
    let (frame_tx, frame_rx) = mpsc::channel::<String>(256);
    lattice_base::resource::tasks::spawn(
        "harness.run",
        stream_run(Arc::clone(&runtime), plan, record_rx, frame_tx),
    );
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header("X-Routed-To", "rust-harness")
        .body(Body::from_stream(FrameStream::new(frame_rx)))
        .unwrap_or_else(|error| {
            refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "stream_unavailable",
                error.to_string(),
            )
        })
}

pub struct FrameStream {
    receiver: mpsc::Receiver<String>,
    heartbeat: tokio::time::Interval,
}

impl FrameStream {
    pub fn new(receiver: mpsc::Receiver<String>) -> Self {
        let period = Duration::from_secs(15);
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

#[cfg(test)]
mod scope_tests {
    use super::*;

    fn request_ctx() -> ExecContext {
        RunScope::new(
            "http-9",
            "POST /harness/run",
            Principal::local_owner(),
            WorkspaceScope {
                workspace_id: "personal".into(),
                root: None,
            },
        )
        .bind(None, Priority::Interactive)
    }

    #[tokio::test]
    async fn cancellation_releases_a_backpressured_stream() {
        let (sender, mut receiver) = mpsc::channel(1);
        let request = request_ctx();
        assert!(send_frame(&sender, "first".into(), &request, || false).await);
        let blocked = send_frame(&sender, "second".into(), &request, || false);
        let cancel = async {
            tokio::task::yield_now().await;
            request.cancel();
        };
        let (sent, ()) = tokio::join!(blocked, cancel);
        assert!(!sent);
        assert_eq!(receiver.try_recv().as_deref(), Ok("first"));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn a_harness_run_is_bound_once_to_the_verified_caller_and_workspace() {
        let request = request_ctx();
        let caller = RunCaller {
            email: "bob@example.com".into(),
            role: "user".into(),
            workspace_id: Some("team-b".into()),
            viewer: None,
            request: Some(request.clone()),
        };
        let exec = caller.bind("harness-abc", "/srv/work");
        assert_eq!(exec.ids().run_id.as_str(), "harness-abc");
        assert_eq!(exec.principal().subject, "bob@example.com");
        assert_eq!(exec.workspace().workspace_id, "team-b");
        assert_eq!(exec.workspace().root.as_deref(), Some("/srv/work"));
        assert!(!exec.is_cancelled());
        request.cancel();
        assert!(exec.is_cancelled());
    }

    #[test]
    fn a_local_caller_without_a_request_gets_a_detached_owner_scope() {
        let exec = RunCaller::default().bind("harness-local", "/srv/work");
        assert!(exec.principal().local_user);
        assert_eq!(exec.workspace().workspace_id, "personal");
        assert_eq!(exec.priority(), Priority::Agent);
    }
}
