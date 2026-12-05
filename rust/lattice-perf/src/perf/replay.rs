use lattice_agent::kernel::agentloop::execution::prompt::ExecutorFrame;
use lattice_agent::kernel::agentloop::{LoopDeps, RunRequest, Runtime};
use lattice_agent::kernel::profile::STANDARD;
use lattice_agent::kernel::state::AgentRunContext;
use lattice_agent::seam::worker::WorkerClient;
use lattice_agent::tools::sandbox::Workspace;
use lattice_harness::prompt::PromptCompiler;
use lattice_harness_api::context::{ContextCategory, PromptSegment, Stability};
use lattice_harness_api::ids::ToolCallId;
use lattice_harness_api::model::{ChatMessage, ContentPart, Role, ToolCall};
use serde_json::{json, Value};

use super::workloads::ReplayCase;
use lattice_agent::kernel::transcript::compact_transcript;

use lattice_host::gateway::agent_bind::product_policy_table;

const RECORDING: &str = include_str!("../../../fixtures/agent_loop/golden/trajectories.json");
const NEXT_STEP: &str = "Execute the next step.";

pub fn requests(case: ReplayCase, stable: bool, session: &str) -> Result<Vec<Vec<Value>>, String> {
    let record: Value = serde_json::from_str(RECORDING).map_err(|e| e.to_string())?;
    let case = record["cases"]
        .as_array()
        .and_then(|cases| cases.iter().find(|c| c["key"] == case.key()))
        .ok_or("missing recorded executor trajectory")?;
    let transcript = case["transcript"]
        .as_array()
        .ok_or("missing recorded transcript")?;
    let mut ctx = AgentRunContext::new();
    let plan = case["scripted_llm"][0]
        .as_str()
        .ok_or("missing recorded plan")?;
    let plan = serde_json::from_str(plan).map_err(|e| format!("invalid recorded plan: {e}"))?;
    let req = RunRequest {
        message: case["message"].as_str().ok_or("missing request")?.into(),
        ..RunRequest::default()
    };
    (ctx.plan, _) = lattice_agent::kernel::plan::normalize_plan(&plan, &req.message);
    let workspace = Workspace::new(std::env::current_dir().map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let mut deps = LoopDeps::new(WorkerClient::new("http://127.0.0.1:1"), workspace);
    deps.policies = product_policy_table();
    deps.tool_names = deps.policies.tools.keys().cloned().collect();
    let result_chars = deps
        .transcript_budget
        .result_chars
        .min(STANDARD.result_chars);
    let runtime = Runtime::new(deps);
    let mut history = Vec::new();
    let mut requests = Vec::new();
    for step in transcript {
        if step["state"] == "EXECUTING" && step["action"].is_string() {
            let frame = runtime.executor_frame(&ctx, &req, STANDARD);
            let messages = if stable {
                stable_messages(frame, &history, session)?
            } else {
                vec![
                    json!({"role":"system","content":format!("{session}\n{}",frame.legacy())}),
                    json!({"role":"user","content":NEXT_STEP}),
                ]
            };
            requests.push(messages);
        }
        if let Some(corrections) = step["corrections"].as_array() {
            ctx.corrections.clone_from(corrections);
        }
        if stable {
            history.extend(compact_transcript(
                std::slice::from_ref(step),
                1,
                result_chars,
            ));
        }
        ctx.transcript.push(step.clone());
    }
    if requests.len() < 2 {
        return Err("replay needs consecutive executor calls".into());
    }
    Ok(requests)
}

fn stable_messages(
    frame: ExecutorFrame,
    history: &[Value],
    session: &str,
) -> Result<Vec<Value>, String> {
    use ContextCategory::{History, Scratchpad, SystemPolicy, ToolResults, UserTurn};
    let mut segments = Vec::new();
    let mut add = |category, stability, message| {
        segments.push(PromptSegment {
            category,
            stability,
            message,
        })
    };
    add(
        SystemPolicy,
        Stability::Static,
        ChatMessage::text(Role::System, format!("{session}\n{}", frame.policy)),
    );
    add(
        UserTurn,
        Stability::SessionStable,
        ChatMessage::text(Role::User, format!("{}{}", frame.session, frame.request)),
    );
    for (index, entry) in history.iter().enumerate() {
        let tool = entry["action"].as_str().filter(|name| {
            entry["state"] == "EXECUTING"
                && *name != "final"
                && (entry.get("result").is_some() || entry.get("error").is_some())
        });
        let Some(name) = tool else {
            add(
                Scratchpad,
                Stability::History,
                ChatMessage::text(Role::Assistant, entry.to_string()),
            );
            continue;
        };
        let mut entry = entry.clone();
        let call_id = ToolCallId::new(format!("recorded-{index}"));
        let args = entry
            .as_object_mut()
            .and_then(|e| e.remove("args"))
            .unwrap_or_else(|| json!({}));
        let call = ToolCall {
            id: call_id.clone(),
            name: name.to_owned(),
            arguments: args,
        };
        let message = ChatMessage {
            role: Role::Assistant,
            parts: vec![ContentPart::ToolCall { call }],
            cache_breakpoint: false,
            name: None,
        };
        add(History, Stability::History, message);
        let failed = entry.get("error").is_some_and(|v| !v.is_null());
        add(
            ToolResults,
            Stability::History,
            ChatMessage::tool_result(call_id, entry.to_string(), failed),
        );
    }
    add(
        UserTurn,
        Stability::TurnVolatile,
        ChatMessage::text(
            Role::User,
            format!("{NEXT_STEP}{}{}", frame.corrections, frame.written),
        ),
    );
    let messages = PromptCompiler::compile(segments).map_err(|e| e.to_string())?;
    lattice_backends::openai_wire::wire_messages("perf-replay", &messages, None)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_steps_extend_every_message_before_the_volatile_tail() {
        let stable = requests(ReplayCase::Clean, true, "fixture").unwrap();
        let legacy = requests(ReplayCase::Clean, false, "fixture").unwrap();
        assert_eq!(legacy.len(), 2);
        assert_eq!(legacy.len(), stable.len());
        let first = &stable[0];
        assert!(stable[1].starts_with(&first[..first.len() - 1]));
        assert_eq!(first[0]["role"], "system");
        assert_eq!(first[1]["role"], "user");
        assert!(stable[1].iter().any(|m| m["role"] == "tool"));
        assert!(stable[1].last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("note.md"));
        assert!(legacy[1][0]["content"]
            .as_str()
            .unwrap()
            .contains("Execution transcript:"));
    }

    #[test]
    fn recorded_retries_extend_the_prefix_without_scheduling_verifier_or_retry_markers() {
        let stable = requests(ReplayCase::Retry, true, "fixture").unwrap();
        let legacy = requests(ReplayCase::Retry, false, "fixture").unwrap();
        assert_eq!(stable.len(), 5);
        assert_eq!(legacy.len(), stable.len());
        for pair in stable.windows(2) {
            assert!(pair[1].starts_with(&pair[0][..pair[0].len() - 1]));
        }
        let last = stable.last().unwrap();
        assert_eq!(last.iter().filter(|m| m["role"] == "tool").count(), 1);
        assert!(last.iter().any(|m| m["content"]
            .as_str()
            .is_some_and(|s| s.contains(r#""retry_attempt":3"#))));
        assert!(legacy.last().unwrap()[0]["content"]
            .as_str()
            .unwrap()
            .contains("older steps compacted"));
    }
}
