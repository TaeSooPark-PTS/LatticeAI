//! What a store of earlier answers promises to the chat path.

use std::collections::BTreeSet;

/// The state of the graph and of the access rules that a turn reads its context under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnswerFence {
    pub lineage: [u8; 16],
    pub seq: u64,
    pub policy: u64,
}

/// The meaning of a question, as one embedding model puts it.
#[derive(Debug, Clone, Copy)]
pub struct QuestionVector<'a> {
    pub model_id: &'a str,
    pub values: &'a [f64],
}

/// A question together with everything else that decides its answer.
#[derive(Debug, Clone, Copy)]
pub struct AnswerAsk<'a> {
    pub fence: AnswerFence,
    pub question: &'a str,
    pub vector: Option<QuestionVector<'a>>,
    /// `None` when the reader named no workspace.
    pub workspace: Option<&'a str>,
    /// The person the answer is for, or `None` when nobody is named.
    pub reader: Option<&'a str>,
    /// What the reader may see. `None` means everything.
    pub allowed: Option<&'a BTreeSet<String>>,
    /// The model, its settings and the whole context it is given, without the question.
    pub conditions: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierAnswer {
    pub text: String,
    pub kept_at_ms: i64,
}

/// Answers that may be given again, to the same reader and from the same records.
pub trait AnswerMemory: Send + Sync {
    /// The state to read the context of a turn under. Call it before reading anything.
    ///
    /// `None` means that answers can be neither reused nor kept in this turn.
    fn fence(&self) -> Option<AnswerFence>;

    /// An earlier answer to the same question under the same conditions.
    fn recall(&self, ask: &AnswerAsk<'_>) -> Option<EarlierAnswer>;

    /// Keeps an answer. Returns whether it was one that may be given again.
    fn keep(&self, ask: &AnswerAsk<'_>, answer: &str) -> bool;

    /// Drops every answer given to `reader`, or all of them when nobody is named.
    fn forget(&self, reader: Option<&str>);
}
