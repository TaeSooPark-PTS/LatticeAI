use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub use crate::cancel::{CancelHandle, Cancelled, Scoped};
use crate::code::SandboxExecutor;
use crate::context::PromptSegment;
use crate::ids::{ModelId, RunId};
use crate::memory::MemoryStore;
use crate::model::{
    Constraint, DecisionCode, GenerationResponse, ModelBackend, ReasoningControl, RepairKind,
    SamplingIntent, StopReason, TaskClass, TokenSink, ToolSpec,
};
use crate::retrieval::Retriever;
use crate::security::IpcTransport;
use crate::tool::ToolRegistry;
use crate::{BoxFuture, HarnessError, HarnessResult};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecIds {
    pub run_id: RunId,
    pub session_id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub subject: String,
    pub role: String,
    pub local_user: bool,
}

impl Principal {
    pub fn local_owner() -> Self {
        Self {
            subject: "local-user".into(),
            role: "owner".into(),
            local_user: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceScope {
    pub workspace_id: String,
    pub root: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Background,
    Agent,
    Interactive,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ChildLimits {
    pub max_tokens: Option<u64>,
    pub max_tool_calls: Option<u32>,
    pub deadline: Option<Instant>,
    pub priority: Option<Priority>,
}

pub struct BudgetCell {
    tokens_left: AtomicU64,
    tool_calls_left: AtomicU32,
    wall_deadline_ms: AtomicU64,
}

pub struct TokenReservation<'a> {
    budget: &'a BudgetCell,
    held: u64,
}

impl TokenReservation<'_> {
    pub fn settle(mut self, used: u64) -> HarnessResult<()> {
        if used > self.held {
            let extra = used - self.held;
            self.held = 0;
            self.budget.consume_tokens(extra)?;
        } else {
            self.held -= used;
        }
        Ok(())
    }
}
impl Drop for TokenReservation<'_> {
    fn drop(&mut self) {
        if self.held != 0 {
            self.budget
                .tokens_left
                .fetch_add(self.held, Ordering::AcqRel);
        }
    }
}

impl BudgetCell {
    pub fn reserve_tokens(&self, amount: u64) -> HarnessResult<TokenReservation<'_>> {
        let left = self.consume_tokens(amount)?;
        Ok(TokenReservation {
            budget: self,
            held: if left == u64::MAX { 0 } else { amount },
        })
    }

    pub fn new(tokens: u64, tool_calls: u32, wall_deadline_ms: u64) -> Self {
        Self {
            tokens_left: AtomicU64::new(tokens),
            tool_calls_left: AtomicU32::new(tool_calls),
            wall_deadline_ms: AtomicU64::new(wall_deadline_ms),
        }
    }

    pub fn unlimited() -> Self {
        Self::new(u64::MAX, u32::MAX, u64::MAX)
    }

    pub fn tokens_left(&self) -> u64 {
        self.tokens_left.load(Ordering::Acquire)
    }

    pub fn tool_calls_left(&self) -> u32 {
        self.tool_calls_left.load(Ordering::Acquire)
    }

    pub fn wall_deadline_ms(&self) -> u64 {
        self.wall_deadline_ms.load(Ordering::Acquire)
    }

    pub fn consume_tokens(&self, amount: u64) -> HarnessResult<u64> {
        let mut current = self.tokens_left.load(Ordering::Acquire);
        loop {
            if current == u64::MAX {
                return Ok(u64::MAX);
            }
            if amount > current {
                return Err(HarnessError::BudgetExceeded {
                    budget: "tokens".into(),
                    limit: current,
                    requested: amount,
                });
            }
            match self.tokens_left.compare_exchange_weak(
                current,
                current - amount,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(current - amount),
                Err(actual) => current = actual,
            }
        }
    }

    pub fn consume_tool_call(&self) -> HarnessResult<u32> {
        let mut current = self.tool_calls_left.load(Ordering::Acquire);
        loop {
            if current == u32::MAX {
                return Ok(u32::MAX);
            }
            if current == 0 {
                return Err(HarnessError::BudgetExceeded {
                    budget: "tool_calls".into(),
                    limit: 0,
                    requested: 1,
                });
            }
            match self.tool_calls_left.compare_exchange_weak(
                current,
                current - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(current - 1),
                Err(actual) => current = actual,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InferenceEvent {
    pub call_id: String,
    pub task: TaskClass,
    pub model_digest: String,
    pub engine: String,
    pub engine_build: String,
    pub template_hash: String,
    pub plan_hash: String,
    pub prompt_tokens: u32,
    pub cached_tokens: u32,
    pub cached_tokens_estimated: bool,
    pub prefill_ms: u32,
    pub ttft_ms: u32,
    pub decode_tokens: u32,
    pub decode_ms: u32,
    pub think_tokens: u32,
    pub repairs: Vec<RepairKind>,
    pub stop: StopReason,
    pub decisions: Vec<DecisionCode>,
}

impl InferenceEvent {
    pub fn reuse_ratio(&self) -> f32 {
        if self.prompt_tokens == 0 {
            0.0
        } else {
            (self.cached_tokens as f32 / self.prompt_tokens as f32).clamp(0.0, 1.0)
        }
    }
}

pub trait TraceSink: Send + Sync {
    fn record_inference(&self, event: InferenceEvent);
}

#[derive(Default)]
pub struct InMemoryTraceSink {
    events: Mutex<Vec<InferenceEvent>>,
}

impl InMemoryTraceSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn snapshot(&self) -> Vec<InferenceEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl TraceSink for InMemoryTraceSink {
    fn record_inference(&self, event: InferenceEvent) {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(event);
    }
}

pub struct RecentTraceSink {
    capacity: usize,
    events: Mutex<VecDeque<InferenceEvent>>,
}

impl RecentTraceSink {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            events: Mutex::new(VecDeque::new()),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn snapshot(&self) -> Vec<InferenceEvent> {
        self.events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .cloned()
            .collect()
    }
}

impl TraceSink for RecentTraceSink {
    fn record_inference(&self, event: InferenceEvent) {
        let mut events = self
            .events
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        while events.len() >= self.capacity {
            events.pop_front();
        }
        events.push_back(event);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InferenceRequest {
    pub model: Option<ModelId>,
    pub task: TaskClass,
    pub segments: Vec<PromptSegment>,
    pub tools: Vec<ToolSpec>,
    pub constraint: Constraint,
    pub reasoning: ReasoningControl,
    pub sampling: SamplingIntent,
    pub max_tokens: u32,
    pub stop: Vec<String>,
    pub prefill: String,
    pub cache_key: String,
    pub timeout_ms: u64,
}

impl InferenceRequest {
    pub fn new(task: TaskClass, segments: Vec<PromptSegment>) -> Self {
        Self {
            model: None,
            task,
            segments,
            tools: Vec::new(),
            constraint: Constraint::None,
            reasoning: ReasoningControl::Auto,
            sampling: SamplingIntent::ProfileDefault,
            max_tokens: 1024,
            stop: Vec::new(),
            prefill: String::new(),
            cache_key: String::new(),
            timeout_ms: 120_000,
        }
    }
}

pub trait InferencePort: Send + Sync {
    fn infer_branch<'a>(
        &'a self,
        ctx: &'a ExecContext,
        request: InferenceRequest,
        _shared: &'a mut crate::model_kv::SharedPrompt,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>> {
        self.infer(ctx, request, None)
    }

    fn infer<'a>(
        &'a self,
        ctx: &'a ExecContext,
        request: InferenceRequest,
        sink: Option<Arc<dyn TokenSink>>,
    ) -> BoxFuture<'a, HarnessResult<GenerationResponse>>;
}

pub trait InferencePortFactory: Send + Sync {
    fn port_for(&self, backend: Arc<dyn ModelBackend>) -> Arc<dyn InferencePort>;
}

pub struct ResourceReservation {
    bytes: u64,
    on_release: Option<Box<dyn FnOnce(u64) + Send + Sync>>,
}

impl ResourceReservation {
    pub fn new(bytes: u64, on_release: impl FnOnce(u64) + Send + Sync + 'static) -> Self {
        Self {
            bytes,
            on_release: Some(Box::new(on_release)),
        }
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for ResourceReservation {
    fn drop(&mut self) {
        if let Some(release) = self.on_release.take() {
            release(self.bytes);
        }
    }
}

pub trait ResourcePort: Send + Sync {
    fn reserve(
        &self,
        consumer: &'static str,
        bytes: u64,
        priority: Priority,
    ) -> HarnessResult<ResourceReservation>;

    fn reserved_bytes(&self) -> u64;
}

#[derive(Default)]
pub struct AtomicResourcePort {
    limit_bytes: u64,
    reserved: Arc<AtomicU64>,
}

impl AtomicResourcePort {
    pub fn new(limit_bytes: u64) -> Self {
        Self {
            limit_bytes,
            reserved: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl ResourcePort for AtomicResourcePort {
    fn reserve(
        &self,
        consumer: &'static str,
        bytes: u64,
        _priority: Priority,
    ) -> HarnessResult<ResourceReservation> {
        let mut current = self.reserved.load(Ordering::Acquire);
        loop {
            let next = current.saturating_add(bytes);
            if self.limit_bytes > 0 && next > self.limit_bytes {
                return Err(HarnessError::BudgetExceeded {
                    budget: format!("memory:{consumer}"),
                    limit: self.limit_bytes,
                    requested: next,
                });
            }
            match self.reserved.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
        let counter = Arc::clone(&self.reserved);
        Ok(ResourceReservation::new(bytes, move |released| {
            counter.fetch_sub(released, Ordering::AcqRel);
        }))
    }

    fn reserved_bytes(&self) -> u64 {
        self.reserved.load(Ordering::Acquire)
    }
}

#[derive(Clone, Default)]
pub struct Ports {
    pub inference: Option<Arc<dyn InferencePort>>,
    pub tools: Option<Arc<dyn ToolRegistry>>,
    pub retrieval: Option<Arc<dyn Retriever>>,
    pub memory: Option<Arc<dyn MemoryStore>>,
    pub sandbox: Option<Arc<dyn SandboxExecutor>>,
    pub ipc: Option<Arc<dyn IpcTransport>>,
    pub resources: Option<Arc<dyn ResourcePort>>,
}

struct ExecInner {
    ids: ExecIds,
    principal: Principal,
    workspace: WorkspaceScope,
    priority: Priority,
    deadline: Option<Instant>,
    cancel: CancelHandle,
    budget: Arc<BudgetCell>,
    trace: Arc<dyn TraceSink>,
    ports: Arc<Ports>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunScope {
    pub ids: ExecIds,
    pub principal: Principal,
    pub workspace: WorkspaceScope,
    pub deadline: Option<Instant>,
}

impl RunScope {
    pub fn new(
        run_id: impl Into<String>,
        label: impl Into<String>,
        principal: Principal,
        workspace: WorkspaceScope,
    ) -> Self {
        let run_id = run_id.into();
        Self {
            ids: ExecIds {
                run_id: RunId::new(run_id.clone()),
                session_id: run_id,
                label: label.into(),
            },
            principal,
            workspace,
            deadline: None,
        }
    }

    pub fn with_session(mut self, session_id: impl Into<String>) -> Self {
        self.ids.session_id = session_id.into();
        self
    }

    pub fn with_deadline(mut self, deadline: Option<Instant>) -> Self {
        self.deadline = deadline;
        self
    }

    pub fn bind(self, parent: Option<&ExecContext>, priority: Priority) -> ExecContext {
        match parent {
            Some(parent) => parent.narrow(self),
            None => ExecContext::detached(self, priority),
        }
    }
}

#[derive(Clone)]
pub struct ExecContext {
    inner: Arc<ExecInner>,
}

pub struct ExecContextInit {
    pub ids: ExecIds,
    pub principal: Principal,
    pub workspace: WorkspaceScope,
    pub priority: Priority,
    pub deadline: Option<Instant>,
    pub budget: Arc<BudgetCell>,
    pub trace: Arc<dyn TraceSink>,
    pub ports: Arc<Ports>,
}

impl std::fmt::Debug for ExecContext {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ExecContext")
            .field("ids", &self.inner.ids)
            .field("principal", &self.inner.principal)
            .field("workspace", &self.inner.workspace)
            .field("priority", &self.inner.priority)
            .finish_non_exhaustive()
    }
}

impl ExecContext {
    pub fn new(init: ExecContextInit) -> Self {
        Self::with_cancel(init, CancelHandle::new())
    }

    pub fn new_under(parent: &ExecContext, init: ExecContextInit) -> Self {
        Self::with_cancel(init, parent.inner.cancel.child())
    }

    fn with_cancel(init: ExecContextInit, cancel: CancelHandle) -> Self {
        Self {
            inner: Arc::new(ExecInner {
                ids: init.ids,
                principal: init.principal,
                workspace: init.workspace,
                priority: init.priority,
                deadline: init.deadline,
                cancel,
                budget: init.budget,
                trace: init.trace,
                ports: init.ports,
            }),
        }
    }

    pub fn detached(scope: RunScope, priority: Priority) -> Self {
        Self::new(ExecContextInit {
            ids: scope.ids,
            principal: scope.principal,
            workspace: scope.workspace,
            priority,
            deadline: scope.deadline,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: Arc::new(RecentTraceSink::new(64)),
            ports: Arc::new(Ports::default()),
        })
    }

    pub fn narrow(&self, scope: RunScope) -> Self {
        let deadline = match (self.inner.deadline, scope.deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Self::with_cancel(
            ExecContextInit {
                ids: scope.ids,
                principal: scope.principal,
                workspace: scope.workspace,
                priority: self.inner.priority,
                deadline,
                budget: Arc::clone(&self.inner.budget),
                trace: Arc::clone(&self.inner.trace),
                ports: Arc::clone(&self.inner.ports),
            },
            self.inner.cancel.child(),
        )
    }

    pub fn scope(&self) -> RunScope {
        RunScope {
            ids: self.inner.ids.clone(),
            principal: self.inner.principal.clone(),
            workspace: self.inner.workspace.clone(),
            deadline: self.inner.deadline,
        }
    }

    pub fn ids(&self) -> &ExecIds {
        &self.inner.ids
    }

    pub fn principal(&self) -> &Principal {
        &self.inner.principal
    }

    pub fn workspace(&self) -> &WorkspaceScope {
        &self.inner.workspace
    }

    pub fn priority(&self) -> Priority {
        self.inner.priority
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.inner.deadline
    }

    pub fn remaining_wall(&self) -> Option<Duration> {
        self.inner
            .deadline
            .map(|d| d.saturating_duration_since(Instant::now()))
    }

    pub fn with_inference(&self, port: Arc<dyn InferencePort>) -> Self {
        let mut ports = self.ports().clone();
        ports.inference = Some(port);
        Self::with_cancel(
            ExecContextInit {
                ids: self.ids().clone(),
                principal: self.principal().clone(),
                workspace: self.workspace().clone(),
                priority: self.priority(),
                deadline: self.deadline(),
                budget: self.shared_budget(),
                trace: Arc::clone(&self.inner.trace),
                ports: Arc::new(ports),
            },
            self.cancel_handle(),
        )
    }

    pub async fn generate(
        &self,
        generation: crate::model::GenerationRequest,
        task: TaskClass,
    ) -> HarnessResult<GenerationResponse> {
        self.generate_branch(generation, task, None).await
    }
    pub async fn generate_branch(
        &self,
        generation: crate::model::GenerationRequest,
        task: TaskClass,
        shared: Option<&mut crate::model_kv::SharedPrompt>,
    ) -> HarnessResult<GenerationResponse> {
        use crate::context::{ContextCategory, Stability};
        self.check()?;
        if generation
            .run_id
            .as_ref()
            .is_some_and(|id| id != &self.ids().run_id)
        {
            return Err(HarnessError::invalid("generation belongs to another run"));
        }
        let segments = generation
            .messages
            .into_iter()
            .enumerate()
            .map(|(index, message)| PromptSegment {
                category: ContextCategory::History,
                stability: if index < generation.stable_prefix_messages {
                    Stability::SessionStable
                } else {
                    Stability::TurnVolatile
                },
                message,
            })
            .collect();
        let request = InferenceRequest {
            model: Some(generation.model),
            task,
            segments,
            tools: generation.tools,
            constraint: generation.constraint,
            reasoning: ReasoningControl::Auto,
            max_tokens: generation.sampling.max_tokens,
            stop: generation.sampling.stop.clone(),
            sampling: SamplingIntent::Override(generation.sampling),
            prefill: generation.prefill,
            cache_key: generation.cache_key,
            timeout_ms: generation.timeout_ms,
        };
        match shared {
            Some(shared) => self.inference()?.infer_branch(self, request, shared).await,
            None => self.inference()?.infer(self, request, None).await,
        }
    }

    pub fn shared_budget(&self) -> Arc<BudgetCell> {
        Arc::clone(&self.inner.budget)
    }

    pub fn budget(&self) -> &BudgetCell {
        &self.inner.budget
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.cancel.is_cancelled()
    }

    pub fn cancel(&self) {
        self.inner.cancel.cancel();
    }

    pub fn cancel_handle(&self) -> CancelHandle {
        self.inner.cancel.clone()
    }

    pub fn cancelled(&self) -> Cancelled {
        self.inner.cancel.cancelled()
    }

    pub fn scoped<F: std::future::Future>(&self, future: F) -> Scoped<F> {
        self.inner.cancel.scoped(future)
    }

    pub fn check(&self) -> HarnessResult<()> {
        if self.is_cancelled() {
            return Err(HarnessError::Cancelled {
                reason: "execution context cancelled".into(),
            });
        }
        if let Some(deadline) = self.inner.deadline {
            if Instant::now() >= deadline {
                return Err(HarnessError::Timeout {
                    operation: self.inner.ids.label.clone(),
                    millis: self.inner.budget.wall_deadline_ms(),
                });
            }
        }
        if self.inner.budget.tokens_left() == 0 {
            return Err(HarnessError::BudgetExceeded {
                budget: "tokens".into(),
                limit: 0,
                requested: 1,
            });
        }
        Ok(())
    }

    pub fn child(&self, label: &'static str, limits: ChildLimits) -> HarnessResult<ExecContext> {
        self.check()?;
        let parent_tokens = self.inner.budget.tokens_left();
        let tokens = limits
            .max_tokens
            .map_or(parent_tokens, |cap| cap.min(parent_tokens));
        let parent_tools = self.inner.budget.tool_calls_left();
        let tool_calls = limits
            .max_tool_calls
            .map_or(parent_tools, |cap| cap.min(parent_tools));
        let deadline = match (self.inner.deadline, limits.deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let priority = limits
            .priority
            .map_or(self.inner.priority, |p| p.min(self.inner.priority));
        let budget = Arc::new(BudgetCell::new(
            tokens,
            tool_calls,
            self.inner.budget.wall_deadline_ms(),
        ));
        Ok(Self {
            inner: Arc::new(ExecInner {
                ids: ExecIds {
                    run_id: self.inner.ids.run_id.clone(),
                    session_id: self.inner.ids.session_id.clone(),
                    label: label.to_string(),
                },
                principal: self.inner.principal.clone(),
                workspace: self.inner.workspace.clone(),
                priority,
                deadline,
                cancel: self.inner.cancel.child(),
                budget,
                trace: Arc::clone(&self.inner.trace),
                ports: Arc::clone(&self.inner.ports),
            }),
        })
    }

    pub fn inference(&self) -> HarnessResult<&dyn InferencePort> {
        self.inner
            .ports
            .inference
            .as_deref()
            .ok_or_else(|| HarnessError::not_found("inference port is not attached"))
    }

    pub fn ports(&self) -> &Ports {
        &self.inner.ports
    }

    pub fn reserve(
        &self,
        consumer: &'static str,
        bytes: u64,
    ) -> HarnessResult<ResourceReservation> {
        self.check()?;
        match self.inner.ports.resources.as_deref() {
            Some(port) => port.reserve(consumer, bytes, self.inner.priority),
            None => Ok(ResourceReservation::new(bytes, |_| {})),
        }
    }

    pub fn record_inference(&self, event: InferenceEvent) {
        self.inner.trace.record_inference(event);
    }
}

#[cfg(test)]
#[path = "exec_scope_tests.rs"]
mod scope_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ctx(limit_bytes: u64) -> (ExecContext, Arc<AtomicResourcePort>) {
        let resources = Arc::new(AtomicResourcePort::new(limit_bytes));
        let ports = Arc::new(Ports {
            resources: Some(resources.clone()),
            ..Ports::default()
        });
        let ctx = ExecContext::new(ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("run-1"),
                session_id: "sess-1".into(),
                label: "root".into(),
            },
            principal: Principal::local_owner(),
            workspace: WorkspaceScope {
                workspace_id: "ws-1".into(),
                root: None,
            },
            priority: Priority::Interactive,
            deadline: Some(Instant::now() + Duration::from_secs(60)),
            budget: Arc::new(BudgetCell::new(1_000, 10, 60_000)),
            trace: Arc::new(InMemoryTraceSink::new()),
            ports,
        });
        (ctx, resources)
    }

    #[test]
    fn a_context_built_under_a_request_keeps_its_own_identity_but_shares_its_cancel() {
        let (request, _) = sample_ctx(1024);
        let init = ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new("chat-1"),
                session_id: "ws-2".into(),
                label: "chat".into(),
            },
            principal: Principal {
                subject: "alice@example.com".into(),
                role: "user".into(),
                local_user: false,
            },
            workspace: WorkspaceScope {
                workspace_id: "ws-2".into(),
                root: None,
            },
            priority: Priority::Agent,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace: Arc::new(InMemoryTraceSink::new()),
            ports: Arc::new(Ports::default()),
        };
        let turn = ExecContext::new_under(&request, init);
        assert_eq!(turn.ids().run_id.as_str(), "chat-1");
        assert_eq!(turn.workspace().workspace_id, "ws-2");
        assert_eq!(turn.priority(), Priority::Agent);
        turn.cancel();
        assert!(!request.is_cancelled());
        let (request, _) = sample_ctx(1024);
        let turn = ExecContext::new_under(
            &request,
            ExecContextInit {
                ids: request.ids().clone(),
                principal: Principal::local_owner(),
                workspace: request.workspace().clone(),
                priority: Priority::Interactive,
                deadline: None,
                budget: Arc::new(BudgetCell::unlimited()),
                trace: Arc::new(InMemoryTraceSink::new()),
                ports: Arc::new(Ports::default()),
            },
        );
        request.cancel();
        assert!(turn.is_cancelled());
        assert!(turn.check().is_err());
    }

    #[test]
    fn child_inherits_cancellation_and_clamps_budget_and_priority() {
        let (root, _) = sample_ctx(1024);
        let child = root
            .child(
                "tool",
                ChildLimits {
                    max_tokens: Some(5_000),
                    max_tool_calls: Some(3),
                    deadline: None,
                    priority: Some(Priority::Agent),
                },
            )
            .expect("child");
        assert_eq!(child.budget().tokens_left(), 1_000);
        assert_eq!(child.budget().tool_calls_left(), 3);
        assert_eq!(child.priority(), Priority::Agent);
        assert!(child.check().is_ok());

        root.cancel();
        assert!(child.is_cancelled());
        assert!(child.check().is_err());
    }

    #[test]
    fn reservations_enforce_limit_and_release_on_drop() {
        let (root, resources) = sample_ctx(1_000);
        let r1 = root.reserve("kv", 600).expect("reserve 600");
        assert_eq!(resources.reserved_bytes(), 600);
        assert!(root.reserve("kv", 500).is_err());
        drop(r1);
        assert_eq!(resources.reserved_bytes(), 0);
        let _r2 = root.reserve("kv", 900).expect("reserve after drop");
        assert_eq!(resources.reserved_bytes(), 900);
    }

    #[test]
    fn budget_cell_tracks_tokens_and_tool_calls() {
        let cell = BudgetCell::new(100, 1, 5_000);
        assert_eq!(cell.consume_tokens(60).expect("60"), 40);
        assert!(cell.consume_tokens(50).is_err());
        assert_eq!(cell.consume_tool_call().expect("1st"), 0);
        assert!(cell.consume_tool_call().is_err());
    }

    fn event(call_id: &str) -> InferenceEvent {
        InferenceEvent {
            call_id: call_id.into(),
            task: TaskClass::Chat,
            model_digest: String::new(),
            engine: "mock".into(),
            engine_build: String::new(),
            template_hash: String::new(),
            plan_hash: String::new(),
            prompt_tokens: 0,
            cached_tokens: 0,
            cached_tokens_estimated: false,
            prefill_ms: 0,
            ttft_ms: 0,
            decode_tokens: 0,
            decode_ms: 0,
            think_tokens: 0,
            repairs: Vec::new(),
            stop: StopReason::EndTurn,
            decisions: Vec::new(),
        }
    }

    #[test]
    fn recent_trace_sink_keeps_only_the_newest_events() {
        let sink = RecentTraceSink::new(2);
        assert_eq!(sink.capacity(), 2);
        assert!(sink.snapshot().is_empty());
        for id in ["a", "b", "c"] {
            sink.record_inference(event(id));
        }
        let ids: Vec<String> = sink.snapshot().into_iter().map(|e| e.call_id).collect();
        assert_eq!(ids, ["b", "c"]);
        let floor = RecentTraceSink::new(0);
        floor.record_inference(event("x"));
        floor.record_inference(event("y"));
        assert_eq!(floor.capacity(), 1);
        assert_eq!(floor.snapshot().len(), 1);
    }
}
