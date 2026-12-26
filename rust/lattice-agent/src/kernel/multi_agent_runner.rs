use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::broadcast;

pub use crate::kernel::workflow::CancellationToken;

use crate::kernel::multi_agent::{
    AgentRole, BlackboardArtifact, ConflictRecord, ConflictResolution, ConflictSeverity,
    MultiAgentSession, OrchestrationBudget, OrchestrationStatus, RoleToolScope,
};
use crate::kernel::multi_agent_handoff::{RoleHandoff, RoleLedger};
use crate::kernel::multi_agent_verify::{adjudicate, VerificationInput, VerificationReport};

const EVENT_CAPACITY: usize = 1024;
const DEFAULT_ROLE_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunnerRole {
    Researcher,
    Planner,
    Builder,
    Reviewer,
    Verifier,
}

impl RunnerRole {
    pub const ALL: [RunnerRole; 5] = [
        RunnerRole::Researcher,
        RunnerRole::Planner,
        RunnerRole::Builder,
        RunnerRole::Reviewer,
        RunnerRole::Verifier,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Researcher => "researcher",
            Self::Planner => "planner",
            Self::Builder => "builder",
            Self::Reviewer => "reviewer",
            Self::Verifier => "verifier",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|role| role.as_str() == raw.trim().to_ascii_lowercase())
    }

    pub fn agent_role(self) -> AgentRole {
        match self {
            Self::Researcher => AgentRole::Researcher,
            Self::Planner => AgentRole::Planner,
            Self::Builder => AgentRole::Executor,
            Self::Reviewer => AgentRole::Reviewer,
            Self::Verifier => AgentRole::Supervisor,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolUse {
    pub tool: String,
    pub est_tokens: usize,
    #[serde(default)]
    pub receipt: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoleMode {
    Live,
    #[default]
    Mock,
    Unavailable,
    Error,
}

impl RoleMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Mock => "mock",
            Self::Unavailable => "unavailable",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleClaim {
    pub key: String,
    pub value: String,
    pub critical: bool,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifierVerdict {
    Verified,
    NeedsReview,
    Rejected,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoleOutput {
    pub mode: RoleMode,
    pub summary: String,
    pub artifact: Value,
    pub tool_uses: Vec<ToolUse>,
    pub claims: Vec<RoleClaim>,
    pub sources: Vec<String>,
    pub loop_trace: Option<Value>,
    #[serde(skip)]
    pub source_support: Option<String>,
    pub verdict: Option<VerifierVerdict>,
    pub resolutions: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum MultiAgentEvent {
    RoleStarted {
        run_id: String,
        role: RunnerRole,
    },
    RoleStep {
        run_id: String,
        role: RunnerRole,
        detail: Value,
    },
    BlackboardArtifact {
        run_id: String,
        artifact: BlackboardArtifact,
    },
    ConflictDetected {
        run_id: String,
        conflict: ConflictRecord,
    },
    ConflictResolved {
        run_id: String,
        conflict: ConflictRecord,
    },
    RunCompleted {
        run_id: String,
        status: String,
    },
    RunFailed {
        run_id: String,
        status: String,
        reason: String,
    },
}

impl MultiAgentEvent {
    pub fn name(&self) -> &'static str {
        match self {
            Self::RoleStarted { .. } => "role_started",
            Self::RoleStep { .. } => "role_step",
            Self::BlackboardArtifact { .. } => "blackboard_artifact",
            Self::ConflictDetected { .. } => "conflict_detected",
            Self::ConflictResolved { .. } => "conflict_resolved",
            Self::RunCompleted { .. } => "run_completed",
            Self::RunFailed { .. } => "run_failed",
        }
    }
}

#[derive(Debug, Clone)]
pub struct RoleRequest {
    pub run_id: String,
    pub role: RunnerRole,
    pub goal: String,
    pub workspace_id: String,
    pub blackboard: Vec<BlackboardArtifact>,
    pub conflicts: Vec<ConflictRecord>,
    pub allowed_tools: Vec<String>,
    pub cancel: CancellationToken,
    events: broadcast::Sender<MultiAgentEvent>,
}

impl RoleRequest {
    pub fn step(&self, detail: Value) {
        let _ = self.events.send(MultiAgentEvent::RoleStep {
            run_id: self.run_id.clone(),
            role: self.role,
            detail,
        });
    }
}

pub type RoleFuture = Pin<Box<dyn Future<Output = Result<RoleOutput, String>> + Send>>;
pub type RoleWorker = Arc<dyn Fn(RoleRequest) -> RoleFuture + Send + Sync>;

#[derive(Debug, Clone)]
pub struct MultiAgentRunConfig {
    pub run_id: String,
    pub goal: String,
    pub workspace_id: String,
    pub roles: Vec<RunnerRole>,
    pub budget: OrchestrationBudget,
    pub role_timeout: Duration,
}

impl MultiAgentRunConfig {
    pub fn new(
        run_id: impl Into<String>,
        goal: impl Into<String>,
        workspace_id: impl Into<String>,
    ) -> Self {
        Self {
            run_id: run_id.into(),
            goal: goal.into(),
            workspace_id: workspace_id.into(),
            roles: RunnerRole::ALL.to_vec(),
            budget: OrchestrationBudget::default(),
            role_timeout: DEFAULT_ROLE_TIMEOUT,
        }
    }

    pub fn with_max_budget_steps(mut self, steps: usize) -> Self {
        self.budget.max_total_tool_calls = steps.max(1);
        self
    }

    pub fn with_role_timeout(mut self, timeout: Duration) -> Self {
        self.role_timeout = timeout.max(Duration::from_millis(1));
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RoleView {
    pub role: RunnerRole,
    pub mode: Option<RoleMode>,
    pub status: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub tool_calls: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MultiAgentRunView {
    pub run_id: String,
    pub goal: String,
    pub workspace_id: String,
    pub status: String,
    pub roles: Vec<RoleView>,
    pub blackboard: Vec<BlackboardArtifact>,
    pub conflicts: Vec<ConflictRecord>,
    pub handoffs: Vec<RoleHandoff>,
    pub final_answer: Option<String>,
    pub review_reason: Option<String>,
    pub verification: Option<VerificationReport>,
    pub loop_traces: BTreeMap<String, Value>,
    pub metrics: Value,
}

pub struct MultiAgentRunner {
    config: MultiAgentRunConfig,
    events: broadcast::Sender<MultiAgentEvent>,
    cancel: CancellationToken,
    session: Arc<Mutex<MultiAgentSession>>,
    view: Arc<Mutex<MultiAgentRunView>>,
    outputs: Arc<Mutex<Vec<(RunnerRole, RoleOutput)>>>,
    ledger: Arc<Mutex<RoleLedger>>,
}

pub const TERMINAL_STATUSES: &[&str] = &[
    "completed",
    "failed",
    "cancelled",
    "needs_review",
    "rejected",
    "budget_exhausted",
    "cycle_halted",
];

pub fn is_terminal_status(status: &str) -> bool {
    TERMINAL_STATUSES.contains(&status)
}

fn sanitize_mock(output: &mut RoleOutput) {
    if output.mode == RoleMode::Live {
        return;
    }
    for tool in &mut output.tool_uses {
        tool.receipt = None;
    }
    if output.mode != RoleMode::Mock {
        output.verdict = None;
        output.resolutions.clear();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn session_status(status: OrchestrationStatus) -> &'static str {
    match status {
        OrchestrationStatus::Running => "running",
        OrchestrationStatus::Completed => "completed",
        OrchestrationStatus::NeedsReview => "needs_review",
        OrchestrationStatus::BudgetExhausted => "budget_exhausted",
        OrchestrationStatus::CycleHalted => "cycle_halted",
    }
}

enum Halt {
    Cancelled,
    Stopped(String, String),
}

impl MultiAgentRunner {
    pub fn new(config: MultiAgentRunConfig) -> Self {
        let session = MultiAgentSession::new(
            config.run_id.clone(),
            config.workspace_id.clone(),
            config.budget.clone(),
        );
        let view = MultiAgentRunView {
            run_id: config.run_id.clone(),
            goal: config.goal.clone(),
            workspace_id: config.workspace_id.clone(),
            status: "queued".into(),
            roles: config
                .roles
                .iter()
                .map(|role| RoleView {
                    role: *role,
                    mode: None,
                    status: "pending".into(),
                    summary: None,
                    error: None,
                    tool_calls: 0,
                })
                .collect(),
            blackboard: Vec::new(),
            conflicts: Vec::new(),
            handoffs: Vec::new(),
            final_answer: None,
            review_reason: None,
            verification: None,
            loop_traces: BTreeMap::new(),
            metrics: json!({}),
        };
        let ledger = RoleLedger::new(
            &config.run_id,
            &config.goal,
            &config.workspace_id,
            &config.roles,
        );
        Self {
            config,
            ledger: Arc::new(Mutex::new(ledger)),
            events: broadcast::channel(EVENT_CAPACITY).0,
            cancel: CancellationToken::new(),
            session: Arc::new(Mutex::new(session)),
            view: Arc::new(Mutex::new(view)),
            outputs: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn is_finished(&self) -> bool {
        is_terminal_status(&lock(&self.view).status)
    }

    pub fn run_id(&self) -> &str {
        &self.config.run_id
    }

    pub fn subscribe(&self) -> broadcast::Receiver<MultiAgentEvent> {
        self.events.subscribe()
    }

    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn snapshot(&self) -> MultiAgentRunView {
        lock(&self.view).clone()
    }

    fn emit(&self, event: MultiAgentEvent) {
        let _ = self.events.send(event);
    }

    fn set_mode(&self, role: RunnerRole, mode: RoleMode) {
        let mut view = lock(&self.view);
        if let Some(entry) = view.roles.iter_mut().find(|entry| entry.role == role) {
            entry.mode = Some(mode);
        }
    }

    fn set_role(
        &self,
        role: RunnerRole,
        status: &str,
        summary: Option<String>,
        error: Option<String>,
    ) {
        let mut view = lock(&self.view);
        if let Some(entry) = view.roles.iter_mut().find(|entry| entry.role == role) {
            entry.status = status.to_string();
            if summary.is_some() {
                entry.summary = summary;
            }
            if error.is_some() {
                entry.error = error;
            }
        }
    }

    fn request(&self, role: RunnerRole) -> RoleRequest {
        let session = lock(&self.session);
        let mut allowed_tools: Vec<String> = RoleToolScope::for_role(role.agent_role())
            .allowed_tools
            .into_iter()
            .collect();
        allowed_tools.sort();
        RoleRequest {
            run_id: self.config.run_id.clone(),
            role,
            goal: self.config.goal.clone(),
            workspace_id: self.config.workspace_id.clone(),
            blackboard: session.blackboard.clone(),
            conflicts: session.conflicts.clone(),
            allowed_tools,
            cancel: self.cancel.clone(),
            events: self.events.clone(),
        }
    }

    async fn invoke(&self, worker: &RoleWorker, role: RunnerRole) -> Result<RoleOutput, Halt> {
        if self.cancel.is_cancelled() {
            return Err(Halt::Cancelled);
        }
        self.set_role(role, "running", None, None);
        self.emit(MultiAgentEvent::RoleStarted {
            run_id: self.config.run_id.clone(),
            role,
        });
        let pending = worker(self.request(role));
        let timeout = self.config.role_timeout;
        let outcome = tokio::select! {
            biased;
            _ = self.cancel.cancelled() => return Err(Halt::Cancelled),
            _ = tokio::time::sleep(timeout) => {
                let reason = format!(
                    "{} timed out after {} ms, so its outcome cannot be verified",
                    role.as_str(),
                    timeout.as_millis()
                );
                self.set_role(role, "timed_out", None, Some(reason.clone()));
                return Err(Halt::Stopped("needs_review".into(), reason));
            }
            outcome = pending => outcome,
        };
        let mut output = match outcome {
            Ok(output) => output,
            Err(error) => RoleOutput {
                mode: RoleMode::Error,
                summary: error,
                ..RoleOutput::default()
            },
        };
        if output.mode == RoleMode::Live && output.summary.trim().is_empty() {
            output.mode = RoleMode::Error;
            output.summary = "the model returned an empty output".into();
        }
        if output.mode == RoleMode::Live {
            output.summary = lattice_text::units::check_answer(&output.summary).0;
        }
        sanitize_mock(&mut output);
        self.set_mode(role, output.mode);
        match output.mode {
            RoleMode::Live | RoleMode::Mock => {
                self.absorb(role, &output)?;
                lock(&self.outputs).push((role, output.clone()));
                Ok(output)
            }
            RoleMode::Unavailable => {
                let reason = format!("{} unavailable: {}", role.as_str(), output.summary);
                self.set_role(role, "unavailable", None, Some(output.summary));
                Err(Halt::Stopped("failed".into(), reason))
            }
            RoleMode::Error => {
                let reason = format!("{} failed: {}", role.as_str(), output.summary);
                self.set_role(role, "failed", None, Some(output.summary));
                Err(Halt::Stopped("failed".into(), reason))
            }
        }
    }

    fn absorb(&self, role: RunnerRole, output: &RoleOutput) -> Result<(), Halt> {
        let mut session = lock(&self.session);
        for tool in &output.tool_uses {
            if let Err(error) =
                session.authorize_tool_call(role.agent_role(), &tool.tool, tool.est_tokens)
            {
                let status = match session.status {
                    OrchestrationStatus::Running => "needs_review",
                    other => session_status(other),
                };
                drop(session);
                self.set_role(role, "failed", None, Some(error.clone()));
                return Err(Halt::Stopped(status.into(), error));
            }
        }
        let artifact = session.publish_artifact(
            role.agent_role(),
            &format!("{}:{}", self.config.run_id, role.as_str()),
            role.as_str(),
            json!({
                "summary": output.summary,
                "artifact": output.artifact,
                "claims": output.claims,
                "mode": output.mode,
            }),
            output.sources.clone(),
        );
        drop(session);
        lock(&self.ledger).complete(role, &artifact, crate::kernel::trace::epoch_now());
        {
            let mut view = lock(&self.view);
            view.blackboard.push(artifact.clone());
            if let Some(trace) = &output.loop_trace {
                view.loop_traces.insert(role.as_str().into(), trace.clone());
            }
            if let Some(entry) = view.roles.iter_mut().find(|entry| entry.role == role) {
                entry.tool_calls = output.tool_uses.len();
            }
        }
        self.set_role(role, "completed", Some(output.summary.clone()), None);
        self.emit(MultiAgentEvent::BlackboardArtifact {
            run_id: self.config.run_id.clone(),
            artifact,
        });
        Ok(())
    }

    fn handoff(&self, from: RunnerRole, to: RunnerRole) -> Result<(), Halt> {
        let mut session = lock(&self.session);
        session
            .record_handoff(
                from.agent_role(),
                to.agent_role(),
                &format!("{}->{}", from.as_str(), to.as_str()),
            )
            .map_err(|error| Halt::Stopped(session_status(session.status).into(), error))?;
        let taken = lock(&self.ledger)
            .hand_over(
                from,
                to,
                &session.blackboard,
                crate::kernel::trace::epoch_now(),
            )
            .map_err(|refusal| {
                Halt::Stopped(
                    "needs_review".into(),
                    format!("{} refused the handoff: {refusal}", to.as_str()),
                )
            })?;
        lock(&self.view).handoffs.push(taken);
        Ok(())
    }

    fn detect_conflicts(&self, builder: &RoleOutput, reviewer: &RoleOutput) {
        let mut found = Vec::new();
        for a in &builder.claims {
            for b in reviewer
                .claims
                .iter()
                .filter(|b| b.key.trim().eq_ignore_ascii_case(a.key.trim()))
            {
                if a.value.trim().eq_ignore_ascii_case(b.value.trim()) {
                    continue;
                }
                let mut sources = a.sources.clone();
                sources.extend(b.sources.iter().cloned());
                sources.sort();
                sources.dedup();
                found.push(ConflictRecord {
                    conflict_id: format!("{}:conflict:{}", self.config.run_id, a.key.trim()),
                    role_a: RunnerRole::Builder.agent_role(),
                    role_b: RunnerRole::Reviewer.agent_role(),
                    claim_a: format!("{}: {}", a.key, a.value),
                    claim_b: format!("{}: {}", b.key, b.value),
                    sources,
                    severity: if a.critical || b.critical {
                        ConflictSeverity::High
                    } else {
                        ConflictSeverity::Medium
                    },
                    resolution: ConflictResolution::Open,
                    rationale: None,
                });
            }
        }
        for conflict in found {
            lock(&self.session).surface_conflict(conflict.clone());
            lock(&self.view).conflicts.push(conflict.clone());
            self.emit(MultiAgentEvent::ConflictDetected {
                run_id: self.config.run_id.clone(),
                conflict,
            });
        }
    }

    fn apply_resolutions(&self, verifier: &RoleOutput) {
        let mut resolved = Vec::new();
        {
            let mut session = lock(&self.session);
            for conflict in &mut session.conflicts {
                if conflict.resolution != ConflictResolution::Open {
                    continue;
                }
                let choice = verifier
                    .resolutions
                    .get(&conflict.conflict_id)
                    .map(|text| text.trim())
                    .filter(|text| !text.is_empty());
                if let Some(choice) = choice {
                    conflict.resolution = ConflictResolution::AdjudicatedBySupervisor;
                    conflict.rationale = Some(format!("verifier accepted {choice}"));
                    resolved.push(conflict.clone());
                }
            }
        }
        for conflict in resolved {
            let mut view = lock(&self.view);
            if let Some(slot) = view
                .conflicts
                .iter_mut()
                .find(|c| c.conflict_id == conflict.conflict_id)
            {
                *slot = conflict.clone();
            }
            drop(view);
            self.emit(MultiAgentEvent::ConflictResolved {
                run_id: self.config.run_id.clone(),
                conflict,
            });
        }
    }

    async fn pipeline(&self, worker: &RoleWorker) -> Result<Option<RoleOutput>, Halt> {
        let has = |role: RunnerRole| self.config.roles.contains(&role);
        let mut previous: Option<RunnerRole> = None;
        for role in [RunnerRole::Researcher, RunnerRole::Planner] {
            if has(role) {
                if let Some(from) = previous {
                    self.handoff(from, role)?;
                }
                self.invoke(worker, role).await?;
                previous = Some(role);
            }
        }
        let parallel: Vec<RunnerRole> = [RunnerRole::Builder, RunnerRole::Reviewer]
            .into_iter()
            .filter(|role| has(*role))
            .collect();
        if let Some(from) = previous {
            for role in &parallel {
                self.handoff(from, *role)?;
            }
        }
        let run_if = |role: RunnerRole| async move {
            if has(role) {
                Some(self.invoke(worker, role).await)
            } else {
                None
            }
        };
        let (builder, reviewer) =
            tokio::join!(run_if(RunnerRole::Builder), run_if(RunnerRole::Reviewer));
        let builder = builder.transpose();
        let reviewer = reviewer.transpose();
        let (builder, reviewer) = match (builder, reviewer) {
            (Err(Halt::Cancelled), _) | (_, Err(Halt::Cancelled)) => return Err(Halt::Cancelled),
            (Err(halt), _) | (_, Err(halt)) => return Err(halt),
            (Ok(builder), Ok(reviewer)) => (builder, reviewer),
        };
        if let (Some(builder), Some(reviewer)) = (&builder, &reviewer) {
            self.detect_conflicts(builder, reviewer);
        }
        if !has(RunnerRole::Verifier) {
            return Ok(None);
        }
        let sources: Vec<RunnerRole> = if parallel.is_empty() {
            previous.into_iter().collect()
        } else {
            parallel
        };
        for from in sources {
            self.handoff(from, RunnerRole::Verifier)?;
        }
        let verdict = self.invoke(worker, RunnerRole::Verifier).await?;
        self.apply_resolutions(&verdict);
        Ok(Some(verdict))
    }

    pub async fn run(&self, worker: RoleWorker) -> MultiAgentRunView {
        let started = tokio::time::Instant::now();
        lock(&self.view).status = "running".into();
        let outcome = self.pipeline(&worker).await;
        let mut verification = None;
        let (status, reason) = match outcome {
            Err(Halt::Cancelled) => (
                "cancelled".to_string(),
                Some("cancelled by request".to_string()),
            ),
            Err(Halt::Stopped(status, reason)) => (status, Some(reason)),
            Ok(None) => (
                "needs_review".to_string(),
                Some("no verifier role ran, so the outcome cannot be verified".to_string()),
            ),
            Ok(Some(verifier)) => {
                let settled = lock(&self.session).finalize_by_supervisor();
                let conflicts = lock(&self.session).conflicts.clone();
                let outputs: Vec<(RunnerRole, RoleOutput)> = lock(&self.outputs)
                    .iter()
                    .filter(|(role, _)| *role != RunnerRole::Verifier)
                    .cloned()
                    .collect();
                let report = adjudicate(&VerificationInput {
                    verifier: &verifier,
                    outputs: &outputs,
                    conflicts: &conflicts,
                    settled,
                });
                let mapped = match (report.verdict, settled) {
                    (
                        _,
                        OrchestrationStatus::BudgetExhausted | OrchestrationStatus::CycleHalted,
                    ) => (
                        session_status(settled).to_string(),
                        Some("orchestration did not settle cleanly".to_string()),
                    ),
                    (VerifierVerdict::Verified, _) => ("completed".to_string(), None),
                    (VerifierVerdict::Rejected, _) => {
                        ("rejected".to_string(), Some(report.reasons.join("; ")))
                    }
                    (VerifierVerdict::NeedsReview, _) => {
                        ("needs_review".to_string(), Some(report.reasons.join("; ")))
                    }
                };
                verification = Some(report);
                mapped
            }
        };
        let session = lock(&self.session).clone();
        let mut view = lock(&self.view);
        for role in &mut view.roles {
            if role.status == "pending" || role.status == "running" {
                role.status = if status == "cancelled" {
                    "cancelled".into()
                } else {
                    "skipped".into()
                };
            }
        }
        if status == "completed" {
            view.final_answer = view
                .roles
                .iter()
                .find(|r| r.role == RunnerRole::Builder)
                .or_else(|| view.roles.iter().rev().find(|r| r.summary.is_some()))
                .and_then(|r| r.summary.clone());
        }
        view.status = status.clone();
        view.review_reason = reason.clone();
        view.verification = verification;
        view.conflicts = session.conflicts.clone();
        view.metrics = json!({
            "total_tool_calls": session.total_tool_calls,
            "total_tokens": session.total_tokens,
            "total_handoffs": session.total_handoffs,
            "elapsed_ms": started.elapsed().as_millis() as u64,
        });
        let snapshot = view.clone();
        drop(view);
        let run_id = self.config.run_id.clone();
        self.emit(match (status.as_str(), reason) {
            ("completed" | "needs_review" | "rejected", _) => {
                MultiAgentEvent::RunCompleted { run_id, status }
            }
            (_, reason) => MultiAgentEvent::RunFailed {
                run_id,
                status,
                reason: reason.unwrap_or_default(),
            },
        });
        snapshot
    }
}

pub fn parse_roles(raw: &[String]) -> Result<Vec<RunnerRole>, String> {
    if raw.is_empty() {
        return Ok(RunnerRole::ALL.to_vec());
    }
    let mut roles = Vec::new();
    for name in raw {
        let role = RunnerRole::parse(name).ok_or_else(|| format!("unknown role '{name}'"))?;
        if !roles.contains(&role) {
            roles.push(role);
        }
    }
    roles.sort();
    Ok(roles)
}
