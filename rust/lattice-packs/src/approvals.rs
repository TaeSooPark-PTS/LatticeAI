//! Questions to the owner while a pack waits.

use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lattice_plugin_api::manifest::EffectGrade;
use lattice_plugin_api::types::{ErrorCode, PackError, PackResult};
use serde::Serialize;
use serde_json::Value;

use crate::services::Caller;
use crate::{lock, now_ms};

/// How often a waiting pack looks whether its run was cancelled.
const LOOK: Duration = Duration::from_millis(100);

/// One thing that a pack wants to do outside of its sandbox.
#[derive(Debug, Clone, Serialize)]
pub struct Question {
    pub id: String,
    pub run: String,
    pub pack: String,
    pub kind: String,
    pub grade: EffectGrade,
    pub summary: String,
    pub payload: Value,
    pub asked_at_ms: u64,
    #[serde(skip)]
    pub caller: Caller,
}

struct Open {
    question: Question,
    answer: Option<bool>,
}

/// Open questions of all runs.
pub struct Approvals {
    open: Mutex<BTreeMap<String, Open>>,
    answered: Condvar,
    patience: Duration,
}

impl Default for Approvals {
    fn default() -> Self {
        Self::new(Duration::from_secs(300))
    }
}

impl Approvals {
    /// A question without an answer after `patience` counts as refused.
    pub fn new(patience: Duration) -> Self {
        Self {
            open: Mutex::default(),
            answered: Condvar::new(),
            patience,
        }
    }

    /// Waits for the owner's answer.
    pub(crate) fn ask(
        &self,
        mut question: Question,
        cancelled: impl Fn() -> bool,
    ) -> PackResult<bool> {
        question.id = crate::runs::random_id()?;
        question.asked_at_ms = now_ms();
        let id = question.id.clone();
        let deadline = Instant::now() + self.patience;
        let mut open = lock(&self.open);
        open.insert(
            id.clone(),
            Open {
                question,
                answer: None,
            },
        );
        loop {
            if let Some(answer) = open.get(&id).and_then(|open| open.answer) {
                open.remove(&id);
                return Ok(answer);
            }
            if cancelled() || Instant::now() > deadline {
                open.remove(&id);
                return Err(if cancelled() {
                    PackError::new(ErrorCode::Cancelled, "the run was cancelled")
                } else {
                    PackError::denied("nobody answered in time")
                });
            }
            open = self
                .answered
                .wait_timeout(open, LOOK)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Questions that this person has to answer.
    pub fn open(&self, caller: &Caller) -> Vec<Question> {
        lock(&self.open)
            .values()
            .filter(|open| open.answer.is_none() && open.question.caller == *caller)
            .map(|open| open.question.clone())
            .collect()
    }

    /// Answers a question once. False when there is no such question for this person.
    pub fn answer(&self, caller: &Caller, id: &str, approve: bool) -> bool {
        let mut open = lock(&self.open);
        let Some(open) = open
            .get_mut(id)
            .filter(|open| open.answer.is_none() && open.question.caller == *caller)
        else {
            return false;
        };
        open.answer = Some(approve);
        self.answered.notify_all();
        true
    }
}
