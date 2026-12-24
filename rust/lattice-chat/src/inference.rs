mod backend;
mod stream;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use lattice_base::resource::kv::{ServerSlots, SlotLease};
use lattice_egress::llm_http::{Completion, LlmHttp, Provider};
use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
use lattice_harness_api::exec::{
    BudgetCell, ExecContext, ExecContextInit, ExecIds, InferenceEvent, InferencePort,
    InferencePortFactory, InferenceRequest, Ports, Principal, Priority, RecentTraceSink, TraceSink,
    WorkspaceScope,
};
use lattice_harness_api::ids::{ModelId, RunId};
use lattice_harness_api::model::{
    BackendKind, ChatMessage, ModelBackend, ModelLocality, Role, SamplingIntent, SamplingParams,
    TaskClass,
};
use lattice_harness_api::HarnessError;

use backend::{LlmHttpBackend, WireTurn};
pub use stream::GatewayStream;
use stream::StreamSignal;

const RECENT_EVENTS: usize = 256;
const LOCAL_WORKSPACE: &str = "personal";

#[derive(Clone)]
pub struct RequestScope(ExecContext);

impl std::fmt::Debug for RequestScope {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_tuple("RequestScope")
            .field(&self.0.ids().run_id.as_str())
            .finish()
    }
}

impl PartialEq for RequestScope {
    fn eq(&self, other: &Self) -> bool {
        self.0.ids().run_id == other.0.ids().run_id
    }
}

impl Eq for RequestScope {}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatCaller {
    subject: Option<String>,
    workspace_id: Option<String>,
    request: Option<RequestScope>,
}

fn present(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

impl ChatCaller {
    pub fn new(email: Option<&str>, workspace_id: Option<&str>) -> Self {
        Self {
            subject: present(email),
            workspace_id: present(workspace_id),
            request: None,
        }
    }

    pub fn local() -> Self {
        Self::default()
    }

    pub fn within(mut self, request: Option<&ExecContext>) -> Self {
        self.request = request.cloned().map(RequestScope);
        self
    }

    pub fn request(&self) -> Option<&ExecContext> {
        self.request.as_ref().map(|scope| &scope.0)
    }

    pub fn principal(&self) -> Principal {
        match &self.subject {
            Some(subject) => Principal {
                subject: subject.clone(),
                role: "user".into(),
                local_user: false,
            },
            None => Principal::local_owner(),
        }
    }

    /// Who asks, for a model runtime that is reached over a connection of its own.
    pub fn asker(&self) -> serde_json::Value {
        serde_json::json!({
            "workspace": self.workspace().workspace_id,
            "person": self.principal().subject,
        })
    }

    pub fn workspace(&self) -> WorkspaceScope {
        WorkspaceScope {
            workspace_id: self
                .workspace_id
                .clone()
                .unwrap_or_else(|| LOCAL_WORKSPACE.into()),
            root: None,
        }
    }
}

#[derive(Clone)]
pub struct ChatRoute {
    pub transport: LlmHttp,
    pub engine: BackendKind,
    pub locality: ModelLocality,
    pub slots: Option<ServerSlots>,
}

/// Has the server answer on the slot that was set aside for the request.
pub(crate) fn on_slot(transport: LlmHttp, lease: Option<&SlotLease>) -> LlmHttp {
    match lease.map(SlotLease::granted) {
        Some(slot) => transport.with_slot(slot.id, slot.cache_prompt),
        None => transport,
    }
}

impl std::fmt::Debug for ChatRoute {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ChatRoute")
            .field("engine", &self.engine)
            .field("locality", &self.locality)
            .finish_non_exhaustive()
    }
}

impl ChatRoute {
    pub fn local(transport: LlmHttp, provider_name: &str) -> Self {
        Self {
            transport,
            engine: local_engine(provider_name),
            locality: ModelLocality::Local,
            slots: None,
        }
    }

    pub fn with_slots(mut self, slots: Option<ServerSlots>) -> Self {
        self.slots = slots;
        self
    }

    pub fn cloud(transport: LlmHttp, provider: Provider) -> Self {
        Self {
            transport,
            engine: match provider {
                Provider::Anthropic => BackendKind::Anthropic,
                Provider::Gemini => BackendKind::Gemini,
                Provider::OpenAi => BackendKind::OpenAiCompatible,
            },
            locality: ModelLocality::Cloud,
            slots: None,
        }
    }
}

pub fn local_engine(provider_name: &str) -> BackendKind {
    match provider_name.trim().to_ascii_lowercase().as_str() {
        "llamacpp" => BackendKind::LlamaCpp,
        "ollama" => BackendKind::Ollama,
        "omlx" => BackendKind::Mlx,
        _ => BackendKind::OpenAiCompatible,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ChatGate<'a> {
    pub inference: &'a ChatInference,
    pub caller: &'a ChatCaller,
}

pub struct ChatInference {
    factory: Arc<dyn InferencePortFactory>,
    trace: Arc<RecentTraceSink>,
    runs: AtomicU64,
}

impl std::fmt::Debug for ChatInference {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ChatInference")
            .field("runs", &self.runs.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

pub(crate) fn max_tokens_of(value: i64) -> u32 {
    u32::try_from(value.max(0)).unwrap_or(u32::MAX)
}

pub fn chat_request(completion: &Completion<'_>, task: TaskClass) -> InferenceRequest {
    let segment = |category, stability, role, text: &str| PromptSegment {
        category,
        stability,
        message: ChatMessage::text(role, text),
    };
    let mut segments = Vec::with_capacity(completion.history.len() + 2);
    segments.push(segment(
        ContextCategory::SystemPolicy,
        Stability::Static,
        Role::System,
        completion.system,
    ));
    segments.extend(completion.history.iter().map(|message| {
        let role = match message.role {
            lattice_base::chat_layout::HistoryRole::User => Role::User,
            lattice_base::chat_layout::HistoryRole::Assistant => Role::Assistant,
        };
        segment(
            ContextCategory::History,
            Stability::History,
            role,
            &message.content,
        )
    }));
    segments.push(segment(
        ContextCategory::UserTurn,
        Stability::Turn,
        Role::User,
        completion.user,
    ));
    let max_tokens = max_tokens_of(completion.max_tokens);
    let mut request = InferenceRequest::new(task, segments);
    request.model = Some(ModelId::new(completion.model));
    request.max_tokens = max_tokens;
    request.sampling = SamplingIntent::Override(SamplingParams {
        temperature: completion.temperature as f32,
        max_tokens,
        stop: Vec::new(),
        ..SamplingParams::default()
    });
    request
}

impl ChatInference {
    pub fn new(factory: Arc<dyn InferencePortFactory>) -> Self {
        Self {
            factory,
            trace: Arc::new(RecentTraceSink::new(RECENT_EVENTS)),
            runs: AtomicU64::new(0),
        }
    }

    pub fn events(&self) -> Vec<InferenceEvent> {
        self.trace.snapshot()
    }

    pub fn context(
        &self,
        port: Arc<dyn InferencePort>,
        caller: &ChatCaller,
        label: &str,
    ) -> ExecContext {
        let run = self.runs.fetch_add(1, Ordering::Relaxed) + 1;
        let trace: Arc<dyn TraceSink> = self.trace.clone();
        let workspace = caller.workspace();
        let init = ExecContextInit {
            ids: ExecIds {
                run_id: RunId::new(format!("chat-{run}")),
                session_id: workspace.workspace_id.clone(),
                label: label.into(),
            },
            principal: caller.principal(),
            workspace,
            priority: Priority::Interactive,
            deadline: None,
            budget: Arc::new(BudgetCell::unlimited()),
            trace,
            ports: Arc::new(Ports {
                inference: Some(port),
                ..Ports::default()
            }),
        };
        match caller.request() {
            Some(request) => ExecContext::new_under(request, init),
            None => ExecContext::new(init),
        }
    }

    pub async fn open(
        &self,
        route: ChatRoute,
        completion: Completion<'_>,
        task: TaskClass,
        caller: &ChatCaller,
    ) -> Result<GatewayStream, String> {
        let signal = Arc::new(StreamSignal::default());
        let backend = Arc::new(LlmHttpBackend::new(
            route,
            WireTurn::from(&completion),
            Arc::clone(&signal),
        ));
        let port = self.factory.port_for(backend);
        let ctx = self.context(Arc::clone(&port), caller, "chat");
        let request = chat_request(&completion, task);
        let mut stream = GatewayStream::start(port, ctx, request, signal);
        stream.connected().await?;
        Ok(stream)
    }

    pub async fn complete(
        &self,
        backend: Arc<dyn ModelBackend>,
        request: InferenceRequest,
        caller: &ChatCaller,
    ) -> Result<String, String> {
        let port = self.factory.port_for(backend);
        let ctx = self.context(Arc::clone(&port), caller, "chat");
        port.infer(&ctx, request, None)
            .await
            .map(|response| response.text)
            .map_err(|error| match error {
                HarnessError::Backend { detail, .. } => detail,
                other => other.to_string(),
            })
    }
}

#[cfg(test)]
mod tests;
