use std::collections::BTreeSet;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::response::Response;
use lattice_store_api::answers::AnswerSlot;
use lattice_text::numeric::canonical_numbers;
use lattice_text::units::{AnswerChecker, CheckSummary};
use serde_json::{json, Value};

use crate::history::json_body;
use crate::publication::{
    ClaimBuffer, ContextDeps, PublicationGate, PublicationMode, PublicationPermit, Revoked,
};
use crate::sse::data_frame;
use crate::state::ChatState;
use crate::stream::{FrameSink, REVOKED_NOTICE};

const WITHHELD_NOTICE: &str = "[기록에서 확인되지 않는 수치가 있어 이 문장을 표시하지 않았습니다. / A sentence was withheld because its numbers are not in your records.]";

/// What a turn was allowed to read when it started.
#[derive(Debug, Clone)]
pub(crate) struct TurnAccess {
    permit: Arc<PublicationPermit>,
    user: Option<String>,
    workspace_id: Option<String>,
}

impl TurnAccess {
    pub(crate) fn begin(
        state: &ChatState,
        user: &str,
        owner: Option<&str>,
        workspace_id: Option<&str>,
        conversation_id: Option<&str>,
    ) -> Result<Self, Revoked> {
        let mut scopes = vec![
            PublicationGate::workspace_scope(workspace_id),
            PublicationGate::user_scope(owner),
        ];
        if let Some(id) = conversation_id.filter(|id| !id.is_empty()) {
            scopes.push(PublicationGate::conversation_scope(owner, id));
        }
        Ok(Self {
            permit: Arc::new(state.publication.permit(&scopes)?),
            user: Some(user.to_string()).filter(|user| !user.is_empty()),
            workspace_id: workspace_id.map(str::to_string),
        })
    }
}

/// Decides, immediately before each publication, whether the turn may still publish.
pub(crate) struct TurnBarrier {
    state: ChatState,
    access: TurnAccess,
    deps: ContextDeps,
}

impl TurnBarrier {
    /// Fixes the nodes the prompt was built from. Fails when one of them is already hidden.
    pub(crate) fn new(
        state: &ChatState,
        access: TurnAccess,
        mut deps: ContextDeps,
    ) -> Result<Self, Revoked> {
        if !deps.is_empty() {
            let conn = state.read_conn().ok_or(Revoked::Unverifiable)?;
            deps.capture(&conn)?;
        }
        let mut barrier = Self {
            state: state.clone(),
            access,
            deps,
        };
        barrier.check()?;
        Ok(barrier)
    }

    /// The parts of the prompt with the nodes each was filled from.
    pub(crate) fn slots(&self) -> Vec<AnswerSlot> {
        self.deps.slots()
    }

    pub(crate) fn check(&mut self) -> Result<(), Revoked> {
        self.access.permit.check()?;
        if let Some(resolver) = self.state.workspace.as_ref() {
            resolver
                .resolve_write_scope(
                    self.access.workspace_id.as_deref(),
                    self.access.user.as_deref(),
                )
                .map_err(|_| Revoked::Workspace)?;
        }
        let conn = if self.deps.is_empty() {
            None
        } else {
            self.state.read_conn()
        };
        self.deps.verify(conn.as_ref())
    }

    pub(crate) fn mode(&self, local_only: bool) -> PublicationMode {
        PublicationMode::for_turn(
            self.access
                .workspace_id
                .as_deref()
                .is_some_and(|id| !id.is_empty()),
            local_only,
            !self.deps.is_empty(),
        )
        .at_least(self.state.publication_floor)
    }
}

/// Numbers a records answer may state, or no restriction for any other turn.
#[derive(Debug, Default)]
pub(crate) struct NumericEvidence {
    known: Option<BTreeSet<String>>,
}

impl NumericEvidence {
    pub(crate) fn required<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        Self {
            known: Some(texts.into_iter().flat_map(canonical_numbers).collect()),
        }
    }

    fn checked(
        &self,
        mode: PublicationMode,
        claim: &str,
        calculations: &mut AnswerChecker,
        withheld: &mut usize,
    ) -> Option<String> {
        if mode == PublicationMode::NoPublication {
            return None;
        }
        if mode == PublicationMode::TokenStreaming || self.admits(claim) {
            return Some(calculations.check(claim));
        }
        *withheld += 1;
        (*withheld == 1).then(|| WITHHELD_NOTICE.to_owned())
    }

    pub(crate) fn complete(
        &self,
        mode: PublicationMode,
        text: &str,
    ) -> (String, CheckSummary, bool) {
        let mut buffer = ClaimBuffer::new(mode);
        let mut calculations = AnswerChecker::default();
        let mut withheld = 0;
        let mut answer = String::new();
        for claim in buffer.push(text).into_iter().chain(buffer.finish()) {
            if let Some(part) = self.checked(mode, &claim, &mut calculations, &mut withheld) {
                answer.push_str(&part);
            }
        }
        (
            answer,
            calculations.summary(),
            withheld == 0 && mode != PublicationMode::NoPublication,
        )
    }

    fn admits(&self, claim: &str) -> bool {
        let Some(known) = self.known.as_ref() else {
            return true;
        };
        claim.lines().all(|line| {
            let line = line.trim_start();
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            let body = line[digits..]
                .strip_prefix(['.', ')'])
                .filter(|rest| digits > 0 && rest.starts_with(char::is_whitespace))
                .unwrap_or(line);
            canonical_numbers(body)
                .iter()
                .all(|number| known.contains(number))
        })
    }
}

/// Why a stream stopped early.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    Disconnected,
    Revoked(Revoked),
}

/// Sends model text to the reader once the barrier and the evidence admit it.
pub(crate) struct Publisher<'a> {
    sink: &'a FrameSink,
    barrier: &'a mut TurnBarrier,
    buffer: ClaimBuffer,
    mode: PublicationMode,
    evidence: NumericEvidence,
    frame: Box<dyn Fn(&str) -> Value + Send + Sync + 'a>,
    published: String,
    withheld: usize,
    calculations: AnswerChecker,
}

impl<'a> Publisher<'a> {
    pub(crate) fn new(
        sink: &'a FrameSink,
        barrier: &'a mut TurnBarrier,
        mode: PublicationMode,
        evidence: NumericEvidence,
        frame: impl Fn(&str) -> Value + Send + Sync + 'a,
    ) -> Self {
        Self {
            sink,
            barrier,
            buffer: ClaimBuffer::new(mode),
            mode,
            evidence,
            frame: Box::new(frame),
            published: String::new(),
            withheld: 0,
            calculations: AnswerChecker::default(),
        }
    }

    pub(crate) async fn push(&mut self, text: &str) -> Result<(), Stopped> {
        for claim in self.buffer.push(text) {
            self.publish(&claim).await?;
        }
        Ok(())
    }

    /// Publishes what is still held back, after the model has stopped.
    pub(crate) async fn finish(&mut self) -> Result<(), Stopped> {
        match self.buffer.finish() {
            Some(rest) => self.publish(&rest).await,
            None => Ok(()),
        }
    }

    async fn publish(&mut self, claim: &str) -> Result<(), Stopped> {
        self.confirm().await?;
        let Some(text) =
            self.evidence
                .checked(self.mode, claim, &mut self.calculations, &mut self.withheld)
        else {
            return Ok(());
        };
        if !self
            .sink
            .send_gated(
                data_frame(&(self.frame)(&text)),
                &self.barrier.access.permit,
            )
            .await
        {
            return Err(Stopped::Disconnected);
        }
        self.published.push_str(&text);
        Ok(())
    }

    /// Checks the barrier, and tells the reader when it no longer holds.
    pub(crate) async fn confirm(&mut self) -> Result<(), Stopped> {
        if let Err(reason) = self.barrier.check() {
            self.buffer.discard();
            self.sink.send_revoked(reason).await;
            return Err(Stopped::Revoked(reason));
        }
        Ok(())
    }

    /// Sends a frame that may carry context, such as a trace.
    pub(crate) async fn send(&self, frame: &Value) -> bool {
        self.sink
            .send_gated(data_frame(frame), &self.barrier.access.permit)
            .await
    }

    pub(crate) fn published(&self) -> &str {
        &self.published
    }

    pub(crate) fn withheld(&self) -> usize {
        self.withheld
    }

    /// Results of recomputing the calculations in the published text.
    pub(crate) fn calculations(&self) -> CheckSummary {
        self.calculations.summary()
    }
}

/// History text for an answer that was cut short.
pub(crate) fn revoked_answer(published: &str) -> String {
    if published.is_empty() {
        REVOKED_NOTICE.to_string()
    } else {
        format!("{published}\n\n{REVOKED_NOTICE}")
    }
}

/// Trace for an answer that was cut short. It names no source.
pub(crate) fn revoked_trace(reason: Revoked) -> Value {
    json!({"publication": {"revoked": true, "reason": reason.as_str()}})
}

pub(crate) fn revoked_response(reason: Revoked) -> Response {
    json_body(
        StatusCode::FORBIDDEN,
        &json!({"detail": REVOKED_NOTICE, "revoked": true, "reason": reason.as_str()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_answers_may_only_state_known_numbers() {
        let evidence = NumericEvidence::required(["예산은 1,200,000원, 5월 3일", "budget?"]);
        assert!(evidence.admits("예산은 120만 원입니다."));
        assert!(evidence.admits("1. 첫 항목\n2) 둘째 항목"));
        assert!(evidence.admits("날짜는 5월 3일입니다."));
        assert!(!evidence.admits("예산은 130만 원입니다."));
        assert!(!evidence.admits("7. 총 99건"));
        assert!(NumericEvidence::default().admits("42"));
        let (text, _, cache) = evidence.complete(PublicationMode::ClaimBuffered, "Budget 7654321.");
        assert!(!cache && text.contains(WITHHELD_NOTICE) && !text.contains("7654321"));
        let (text, _, cache) = evidence.complete(PublicationMode::NoPublication, "anything");
        assert!(text.is_empty() && !cache);
    }
}
