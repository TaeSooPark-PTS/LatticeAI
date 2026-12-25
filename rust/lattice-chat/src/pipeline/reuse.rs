use std::collections::BTreeSet;
use std::sync::Arc;

use lattice_base::chat_layout::{HistoryMessage, HistoryRole};
use lattice_base::resource::tenants;
use lattice_base::runtime::epoch;
use lattice_search::query_embed::QueryEmbedResolution;
use lattice_store_api::answers::{
    AnswerAsk, AnswerFence, AnswerMemory, EarlierAnswer, QuestionVector,
};
use serde_json::{json, Value};

use crate::contracts::ChatRequest;
use crate::state::ChatState;

/// Ends the cached prompts that a withdrawal concerns, and fixes the state that this turn reads.
///
/// Call it before reading any context. Withdrawals made by this process already ended them when
/// the write returned; this also covers the writes of other processes.
pub(crate) fn begin(state: &ChatState) -> Option<AnswerFence> {
    let conn = state.read_conn()?;
    if lattice_graph_store::retire_withdrawn(&conn).is_err() {
        epoch::retire_every_workspace();
        return None;
    }
    state.answers.as_ref()?.fence()
}

/// Who asks, and what they may see.
pub(crate) struct Reader<'a> {
    pub(crate) workspace: Option<&'a str>,
    pub(crate) email: Option<&'a str>,
    pub(crate) allowed: Option<&'a BTreeSet<String>>,
}

/// What the model reads for one turn, apart from the question.
pub(crate) struct Prompt<'a> {
    pub(crate) model_id: &'a str,
    pub(crate) context: &'a str,
    pub(crate) history: Option<&'a [HistoryMessage]>,
}

/// The question of one turn, prepared for looking up and keeping its answer.
pub(crate) struct Reuse {
    memory: Arc<dyn AnswerMemory>,
    fence: AnswerFence,
    question: String,
    vector: Option<(String, Vec<f64>)>,
    workspace: Option<String>,
    email: Option<String>,
    allowed: Option<BTreeSet<String>>,
    conditions: Vec<String>,
}

/// The query vector, unless it is only a hash of the words.
pub(crate) fn meaning(resolution: &QueryEmbedResolution) -> Option<(String, Vec<f64>)> {
    resolution
        .query_vector
        .as_ref()
        .filter(|query| !query.is_hash_fallback)
        .map(|query| (query.model_id.clone(), query.vector.clone()))
}

impl Reuse {
    pub(crate) fn new(
        state: &ChatState,
        fence: Option<AnswerFence>,
        req: &ChatRequest,
        reader: &Reader<'_>,
        vector: Option<(String, Vec<f64>)>,
        prompt: &Prompt<'_>,
    ) -> Option<Self> {
        let memory = Arc::clone(state.answers.as_ref()?);
        let mut conditions = vec![
            prompt.model_id.to_string(),
            req.max_tokens.to_string(),
            req.temperature.to_string(),
            prompt.history.is_some().to_string(),
            prompt.context.to_string(),
        ];
        for message in prompt.history.unwrap_or_default() {
            conditions.push(
                match message.role {
                    HistoryRole::User => "user",
                    HistoryRole::Assistant => "assistant",
                }
                .to_string(),
            );
            conditions.push(message.content.clone());
        }
        let tenant = reader.email.map(tenants::tenant_of);
        conditions.extend(tenant.filter(|tenant| !tenant.is_empty()));
        Some(Self {
            memory,
            fence: fence.filter(|_| !prompt.model_id.is_empty())?,
            question: req.message.clone(),
            vector,
            workspace: reader.workspace.map(str::to_string),
            email: reader.email.map(str::to_string),
            allowed: reader.allowed.cloned(),
            conditions,
        })
    }

    fn ask(&self) -> AnswerAsk<'_> {
        AnswerAsk {
            fence: self.fence,
            question: &self.question,
            vector: self
                .vector
                .as_ref()
                .map(|(model_id, values)| QuestionVector { model_id, values }),
            workspace: self.workspace.as_deref(),
            reader: self.email.as_deref(),
            allowed: self.allowed.as_ref(),
            conditions: &self.conditions,
        }
    }

    pub(crate) fn recall(&self) -> Option<EarlierAnswer> {
        self.memory.recall(&self.ask())
    }

    pub(crate) fn keep(&self, answer: &str) {
        self.memory.keep(&self.ask(), answer);
    }
}

/// What the reader is told about an answer that was given before.
pub(crate) fn notice(earlier: &EarlierAnswer) -> Value {
    json!({"reused": true, "answered_at_ms": earlier.kept_at_ms})
}
