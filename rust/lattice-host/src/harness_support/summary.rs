use std::collections::BTreeMap;

use lattice_harness::orchestrator::RunOutcome;
use lattice_harness_api::eval::{TrajectoryEvent, TrajectoryRecord};
use lattice_harness_api::tool::{BreakerAction, ToolReport, ToolStatus};
use lattice_harness_api::HarnessError;
use serde_json::{json, Value};

pub fn event_kind(event: &TrajectoryEvent) -> &'static str {
    match event {
        TrajectoryEvent::RunStarted { .. } => "run_started",
        TrajectoryEvent::Routed { .. } => "routed",
        TrajectoryEvent::PromptAssembled { .. } => "prompt_assembled",
        TrajectoryEvent::ModelCall { .. } => "llm_call",
        TrajectoryEvent::ToolCall { .. } => "tool",
        TrajectoryEvent::PolicyDecision { .. } => "policy",
        TrajectoryEvent::Breaker { .. } => "breaker",
        TrajectoryEvent::Verification { .. } => "verification",
        TrajectoryEvent::Compaction { .. } => "compaction",
        TrajectoryEvent::ComputerStep { .. } => "computer_step",
        TrajectoryEvent::ModalityCall { .. } => "modality_call",
        TrajectoryEvent::RunFinished { .. } => "run_finished",
    }
}

fn status_label(status: ToolStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

pub fn staged_proposal(report: &ToolReport) -> Option<String> {
    if report.status != ToolStatus::Staged {
        if let Some(HarnessError::ApprovalRequired { reason, .. }) = &report.error {
            return proposal_id(reason);
        }
        return None;
    }
    match &report.error {
        Some(HarnessError::ApprovalRequired { reason, .. }) => proposal_id(reason),
        _ => None,
    }
}

fn proposal_id(reason: &str) -> Option<String> {
    let (_, tail) = reason.rsplit_once("proposal ")?;
    let id = tail.trim().trim_end_matches('.');
    (!id.is_empty()).then(|| id.to_string())
}

pub fn loop_summary(records: &[TrajectoryRecord], outcome: Option<&RunOutcome>) -> Value {
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let mut tool_outcomes: BTreeMap<String, u64> = BTreeMap::new();
    let mut repairs: BTreeMap<String, u64> = BTreeMap::new();
    let mut policy: BTreeMap<String, u64> = BTreeMap::new();
    let mut parse_errors = 0u64;
    let mut parse_recovered = 0u64;
    let mut corrections = 0u64;
    for record in records {
        *kinds
            .entry(event_kind(&record.event).to_string())
            .or_default() += 1;
        match &record.event {
            TrajectoryEvent::ModelCall {
                repairs: applied,
                parsed,
                ..
            } => {
                if !parsed || !applied.is_empty() {
                    parse_errors += 1;
                }
                if *parsed && !applied.is_empty() {
                    parse_recovered += 1;
                }
                for repair in applied {
                    *repairs.entry(repair.clone()).or_default() += 1;
                }
            }
            TrajectoryEvent::ToolCall { status, .. } => {
                *tool_outcomes.entry(status_label(*status)).or_default() += 1;
            }
            TrajectoryEvent::PolicyDecision { decision, .. } => {
                *policy.entry(decision.clone()).or_default() += 1;
            }
            TrajectoryEvent::Breaker { action, .. } => {
                if matches!(
                    action,
                    BreakerAction::SwitchStrategy | BreakerAction::Escalate
                ) {
                    corrections += 1;
                }
            }
            _ => {}
        }
    }
    let retries: u64 = outcome
        .map(|outcome| {
            outcome
                .tool_reports
                .iter()
                .map(|report| u64::from(report.invocation.attempt.saturating_sub(1)))
                .sum()
        })
        .unwrap_or(0);
    json!({
        "events": records.len(),
        "truncated_events": 0,
        "kind_counts": kinds,
        "llm_calls": kinds.get("llm_call").copied().unwrap_or(0),
        "parse_errors": parse_errors,
        "parse_recovered": parse_recovered,
        "corrections": corrections,
        "retries": retries,
        "tool_outcomes": tool_outcomes,
        "repairs": repairs,
        "policy_decisions": policy,
        "status": outcome.map(|outcome| json!(outcome.status)).unwrap_or(Value::Null),
        "steps": outcome.map(|outcome| outcome.steps).unwrap_or(0),
    })
}

pub fn outcome_json(outcome: &RunOutcome) -> Value {
    let staged: Vec<Value> = outcome
        .tool_reports
        .iter()
        .filter_map(|report| {
            staged_proposal(report).map(|proposal_id| {
                json!({
                    "proposal_id": proposal_id,
                    "tool": report.invocation.tool,
                    "call_id": report.invocation.call_id,
                })
            })
        })
        .collect();
    json!({
        "run_id": outcome.run_id,
        "status": outcome.status,
        "answer": outcome.answer,
        "steps": outcome.steps,
        "model_calls": outcome.model_calls,
        "tool_reports": outcome.tool_reports,
        "usage": outcome.usage,
        "cost_usd": outcome.cost_usd,
        "models_used": outcome.models_used,
        "verification": outcome.verification,
        "stop_reason": outcome.stop_reason,
        "duration_ms": outcome.duration_ms,
        "staged": staged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_harness_api::eval::RunStatus;
    use lattice_harness_api::ids::{ModelId, RunId, ToolCallId};
    use lattice_harness_api::model::{TokenUsage, ToolCallingMode};
    use lattice_harness_api::tool::ToolInvocation;

    fn record(sequence: u64, event: TrajectoryEvent) -> TrajectoryRecord {
        TrajectoryRecord {
            run_id: RunId::new("r"),
            sequence,
            at_ms: 0,
            event,
        }
    }

    fn report(status: ToolStatus, error: Option<HarnessError>, attempt: u32) -> ToolReport {
        ToolReport {
            invocation: ToolInvocation {
                call_id: ToolCallId::new("c"),
                tool: "edit_file".into(),
                arguments: json!({}),
                run_id: RunId::new("r"),
                node_id: None,
                workspace_root: None,
                deadline_ms: 0,
                attempt,
            },
            status,
            output: None,
            error,
            signature: None,
        }
    }

    #[test]
    fn the_summary_counts_calls_repairs_tools_and_retries() {
        let call = |parsed: bool, repairs: Vec<String>| TrajectoryEvent::ModelCall {
            model: ModelId::new("m"),
            mode: ToolCallingMode::JsonRepair,
            usage: TokenUsage::default(),
            latency_ms: 1,
            repairs,
            parsed,
        };
        let records = vec![
            record(0, call(true, Vec::new())),
            record(1, call(true, vec!["trailing_comma".into()])),
            record(2, call(false, Vec::new())),
            record(
                3,
                TrajectoryEvent::ToolCall {
                    tool: "edit_file".into(),
                    status: ToolStatus::Staged,
                    duration_ms: 1,
                    truncated: false,
                    wave: 0,
                },
            ),
            record(
                4,
                TrajectoryEvent::PolicyDecision {
                    action: "tool_call:edit_file".into(),
                    decision: "require_approval".into(),
                    rule: "proposal_first".into(),
                },
            ),
            record(
                5,
                TrajectoryEvent::Breaker {
                    signature: "s".into(),
                    failures: 2,
                    action: BreakerAction::SwitchStrategy,
                },
            ),
            record(
                6,
                TrajectoryEvent::RunFinished {
                    status: RunStatus::Succeeded,
                    steps: 2,
                    cost_usd: 0.0,
                },
            ),
        ];
        let outcome = RunOutcome {
            run_id: RunId::new("r"),
            status: RunStatus::Succeeded,
            answer: "done".into(),
            steps: 2,
            model_calls: 3,
            tool_reports: vec![
                report(
                    ToolStatus::Staged,
                    Some(HarnessError::ApprovalRequired {
                        action: "edit_file".into(),
                        reason: "staged for review as proposal p-1".into(),
                    }),
                    3,
                ),
                report(
                    ToolStatus::Failed,
                    Some(HarnessError::ApprovalRequired {
                        action: "write_file".into(),
                        reason: "staged for review as proposal p-2".into(),
                    }),
                    1,
                ),
                report(ToolStatus::Ok, None, 1),
                report(ToolStatus::Staged, None, 1),
            ],
            usage: TokenUsage::default(),
            cost_usd: 0.0,
            models_used: vec![ModelId::new("m")],
            verification: None,
            stop_reason: None,
            duration_ms: 5,
        };
        let summary = loop_summary(&records, Some(&outcome));
        assert_eq!(summary["llm_calls"], 3);
        assert_eq!(summary["parse_errors"], 2);
        assert_eq!(summary["parse_recovered"], 1);
        assert_eq!(summary["repairs"]["trailing_comma"], 1);
        assert_eq!(summary["tool_outcomes"]["staged"], 1);
        assert_eq!(summary["policy_decisions"]["require_approval"], 1);
        assert_eq!(summary["corrections"], 1);
        assert_eq!(summary["retries"], 2);
        assert_eq!(summary["status"], "succeeded");
        let payload = outcome_json(&outcome);
        let staged: Vec<&str> = payload["staged"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["proposal_id"].as_str().unwrap())
            .collect();
        assert_eq!(staged, vec!["p-1", "p-2"]);
        assert_eq!(loop_summary(&[], None)["status"], Value::Null);
        assert_eq!(proposal_id("staged for review as proposal "), None);
    }
}
