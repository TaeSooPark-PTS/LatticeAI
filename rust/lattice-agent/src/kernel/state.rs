use serde_json::{json, Map, Value};

use crate::kernel::trace::LoopTrace;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentState {
    Idle,
    Planning,
    WaitingApproval,
    Executing,
    Verifying,
    Failed,
    Rollback,
    NeedsReview,
    Done,
}

pub const ALL_STATES: [AgentState; 9] = [
    AgentState::Idle,
    AgentState::Planning,
    AgentState::WaitingApproval,
    AgentState::Executing,
    AgentState::Verifying,
    AgentState::Failed,
    AgentState::Rollback,
    AgentState::NeedsReview,
    AgentState::Done,
];

pub const TERMINAL_STATES: [AgentState; 3] = [
    AgentState::Done,
    AgentState::Failed,
    AgentState::NeedsReview,
];

impl AgentState {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentState::Idle => "IDLE",
            AgentState::Planning => "PLANNING",
            AgentState::WaitingApproval => "WAITING_APPROVAL",
            AgentState::Executing => "EXECUTING",
            AgentState::Verifying => "VERIFYING",
            AgentState::Failed => "FAILED",
            AgentState::Rollback => "ROLLBACK",
            AgentState::NeedsReview => "NEEDS_REVIEW",
            AgentState::Done => "DONE",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        ALL_STATES.into_iter().find(|state| state.as_str() == value)
    }

    pub fn is_terminal(self) -> bool {
        TERMINAL_STATES.contains(&self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentTurn {
    pub tail: String,
    pub reply: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AgentRunContext {
    pub state: AgentState,
    pub trace: LoopTrace,
    pub plan: Map<String, Value>,
    pub transcript: Vec<Value>,
    pub retry_count: u32,
    pub state_history: Vec<String>,
    pub corrections: Vec<Value>,
    pub final_message: String,
    pub rollback_log: Vec<Value>,
    /// The tests the run wrote, and whether they notice a defect.
    pub tests: Vec<crate::kernel::agentloop::test_gate::CheckedTest>,
    /// What was taken back when the run did not finish.
    pub undone: Option<crate::tools::journal::UndoReport>,
    /// The name of the run in the audit chain, and how many of its steps are proven there.
    pub proof: Option<Value>,
    pub executing_model: Option<String>,
    pub reviewing_model: Option<String>,
    pub approved_by_human: bool,
    /// The approval was spoken, so it covers no step that needs a press.
    pub approved_by_voice: bool,
    pub permission_mode: Option<String>,
    pub project_context: String,
    pub self_model_summary: Option<String>,
    pub executor_sent: std::collections::BTreeMap<usize, SentTurn>,
}

impl Default for AgentRunContext {
    fn default() -> Self {
        Self {
            state: AgentState::Idle,
            trace: LoopTrace::default(),
            plan: Map::new(),
            transcript: Vec::new(),
            retry_count: 0,
            state_history: Vec::new(),
            corrections: Vec::new(),
            final_message: String::new(),
            rollback_log: Vec::new(),
            tests: Vec::new(),
            undone: None,
            proof: None,
            executing_model: None,
            reviewing_model: None,
            approved_by_human: false,
            approved_by_voice: false,
            permission_mode: None,
            project_context: String::new(),
            self_model_summary: None,
            executor_sent: std::collections::BTreeMap::new(),
        }
    }
}

impl AgentRunContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn goal(&self) -> String {
        self.plan
            .get("goal")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    pub fn steps(&self) -> Vec<Value> {
        self.plan
            .get("steps")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    pub fn serialize(&self) -> Value {
        let mut payload = json!({
            "state": self.state.as_str(),
            "plan": Value::Object(self.plan.clone()),
            "transcript": self.transcript,
            "retry_count": self.retry_count,
            "state_history": self.state_history,
            "corrections": self.corrections,
            "final_message": self.final_message,
            "rollback_log": self.rollback_log,
            "executing_model": self.executing_model,
            "reviewing_model": self.reviewing_model,
            "approved_by_human": self.approved_by_human,
            "permission_mode": self.permission_mode,
            "trace": {
                "events": self.trace.events,
                "truncated": self.trace.truncated,
            },
        });
        if self.approved_by_voice {
            payload["approved_by_voice"] = json!(true);
        }
        if !self.tests.is_empty() {
            payload["tests"] = json!(self.tests);
        }
        if self.trace.dropped_agent_steps != 0 {
            payload["trace"]["dropped_agent_steps"] = json!(self.trace.dropped_agent_steps);
        }
        payload
    }

    pub fn restore(payload: &Value) -> Self {
        let text = |key: &str| payload.get(key).and_then(Value::as_str);
        let list = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let mut trace = LoopTrace::default();
        trace.events = payload
            .get("trace")
            .and_then(|trace| trace.get("events"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        trace.truncated = payload
            .get("trace")
            .and_then(|trace| trace.get("truncated"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        trace.dropped_agent_steps = payload["trace"]["dropped_agent_steps"]
            .as_u64()
            .unwrap_or(0);
        Self {
            state: text("state")
                .and_then(AgentState::parse)
                .unwrap_or(AgentState::WaitingApproval),
            trace,
            plan: payload
                .get("plan")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default(),
            transcript: list("transcript"),
            retry_count: payload
                .get("retry_count")
                .and_then(Value::as_u64)
                .unwrap_or(0) as u32,
            state_history: list("state_history")
                .iter()
                .map(lattice_base::pystr::py_str)
                .collect(),
            corrections: list("corrections"),
            final_message: text("final_message").unwrap_or_default().to_string(),
            rollback_log: list("rollback_log"),
            tests: payload
                .get("tests")
                .and_then(|tests| serde_json::from_value(tests.clone()).ok())
                .unwrap_or_default(),
            undone: None,
            proof: None,
            executing_model: text("executing_model").map(String::from),
            reviewing_model: text("reviewing_model").map(String::from),
            approved_by_human: payload
                .get("approved_by_human")
                .is_some_and(lattice_base::pystr::is_truthy),
            approved_by_voice: payload["approved_by_voice"] == json!(true),
            permission_mode: text("permission_mode")
                .filter(|mode| !mode.is_empty())
                .map(String::from),
            project_context: String::new(),
            self_model_summary: None,
            executor_sent: std::collections::BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_names_are_the_python_enum_values() {
        assert_eq!(
            ALL_STATES.map(AgentState::as_str).to_vec(),
            vec![
                "IDLE",
                "PLANNING",
                "WAITING_APPROVAL",
                "EXECUTING",
                "VERIFYING",
                "FAILED",
                "ROLLBACK",
                "NEEDS_REVIEW",
                "DONE"
            ]
        );
    }

    #[test]
    fn exactly_three_states_are_terminal() {
        for state in ALL_STATES {
            assert_eq!(
                state.is_terminal(),
                matches!(
                    state,
                    AgentState::Done | AgentState::Failed | AgentState::NeedsReview
                ),
                "{}",
                state.as_str()
            );
        }
        assert!(!AgentState::Rollback.is_terminal(), "rollback continues");
    }

    #[test]
    fn parsing_is_exact_and_never_guesses() {
        assert_eq!(AgentState::parse("DONE"), Some(AgentState::Done));
        assert_eq!(AgentState::parse("done"), None);
        assert_eq!(AgentState::parse("COMPLETE"), None);
    }

    #[test]
    fn a_context_round_trips_through_the_store_contract() {
        let mut ctx = AgentRunContext::new();
        ctx.state = AgentState::WaitingApproval;
        ctx.plan = json!({"goal": "g", "steps": [{"action": "write_file"}]})
            .as_object()
            .expect("plan")
            .clone();
        ctx.transcript = vec![json!({"state": "PLANNING"})];
        ctx.retry_count = 2;
        ctx.state_history = vec!["PLANNING".into()];
        ctx.corrections = vec![json!("reply with JSON")];
        ctx.final_message = "paused".into();
        ctx.rollback_log = vec![json!({"path": "a.md", "existed": false})];
        ctx.executing_model = Some("m-exec".into());
        ctx.reviewing_model = Some("m-review".into());
        ctx.approved_by_human = true;
        ctx.permission_mode = Some("trusted".into());
        ctx.trace = LoopTrace::pinned("t");
        ctx.trace.llm_call("plan", Some("m-exec"));

        let restored = AgentRunContext::restore(&ctx.serialize());
        assert_eq!(restored.serialize(), ctx.serialize());
        assert_eq!(restored.goal(), "g");
        assert_eq!(restored.steps().len(), 1);
        assert_eq!(restored.trace.events.len(), 1);
    }

    #[test]
    fn an_unknown_or_missing_state_restores_as_waiting_approval() {
        for payload in [
            json!({}),
            json!({"state": "SOMETHING_NEW"}),
            json!({"state": null}),
        ] {
            assert_eq!(
                AgentRunContext::restore(&payload).state,
                AgentState::WaitingApproval,
                "{payload}"
            );
        }
    }

    #[test]
    fn a_blank_permission_mode_restores_as_absent() {
        let ctx = AgentRunContext::restore(&json!({"permission_mode": ""}));
        assert_eq!(ctx.permission_mode, None, "falsy stays unstamped");
        let ctx = AgentRunContext::restore(&json!({"permission_mode": "strict"}));
        assert_eq!(ctx.permission_mode.as_deref(), Some("strict"));
    }
}
