mod common;

use common::{
    audit_of, canonical, file_create_actions, loop_deps, loop_deps_with, loop_golden,
    loop_normalize, loop_request, start_replay_worker, PinnedProposalStore,
};
use lattice_agent::kernel::agentloop::Runtime;
use lattice_agent::kernel::state::{AgentRunContext, AgentState};
use lattice_agent::kernel::transcript::{
    artifact_checklist, compact_transcript, files_written, requirement_coverage, truncate_strings,
    PhaseBudgets, TranscriptBudget,
};
use lattice_agent::tools::sandbox::Workspace;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("agent_loop")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn cases(name: &str) -> Vec<Value> {
    loop_golden(name)["cases"]
        .as_array()
        .expect("cases array")
        .clone()
}

fn actions() -> BTreeSet<String> {
    file_create_actions()
}

const RECOVERED_PAST_PYTHON: [&str; 3] = ["broken_unclosed", "double_object", "slice_suffix"];

fn parse_row(case: &Value) -> (Value, Value) {
    let key = case["key"].as_str().expect("key");
    let raw = case["raw"].as_str().expect("raw");
    let actual = match lattice_agent_parse::parse::action::extract_action_details(raw) {
        Ok((action, repairs)) => json!({
            "key": key, "raw": raw, "ok": true,
            "action": Value::Object(action), "repairs": repairs,
        }),
        Err(error) => json!({
            "key": key, "raw": raw, "ok": false,
            "error": loop_normalize(&json!(error.0), "<none>"),
        }),
    };
    let expected = Value::Object(
        case.as_object()
            .expect("row")
            .iter()
            .filter(|(field, _)| field.as_str() != "why")
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect(),
    );
    (actual, expected)
}

#[test]
fn every_recorded_action_parses_the_way_python_parsed_it() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["extract_action_details"].as_array().expect("rows");
    assert!(recorded.len() >= 30, "the grid must stay wide");
    let mut failures = Vec::new();
    let mut checked = 0usize;
    for case in recorded {
        let key = case["key"].as_str().expect("key");
        if RECOVERED_PAST_PYTHON.contains(&key) {
            continue;
        }
        checked += 1;
        let (actual, expected) = parse_row(case);
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!("{key}: {actual} != {expected}"));
        }
    }
    assert_eq!(
        checked,
        recorded.len() - RECOVERED_PAST_PYTHON.len(),
        "a recovered key vanished from the grid"
    );
    common::assert_no_failures(checked, failures, "action parses");
}

#[test]
fn the_extended_parse_rungs_answer_their_recorded_cases() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["extract_action_details_extended"]
        .as_array()
        .expect("rows");
    assert!(recorded.len() >= 13, "the extension grid must stay wide");
    let mut failures = Vec::new();
    let mut recovered = Vec::new();
    for case in recorded {
        let key = case["key"].as_str().expect("key");
        if RECOVERED_PAST_PYTHON.contains(&key) {
            recovered.push(key);
        }
        let (actual, expected) = parse_row(case);
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!("{key}: {actual} != {expected}"));
        }
    }
    recovered.sort_unstable();
    assert_eq!(
        recovered,
        RECOVERED_PAST_PYTHON.to_vec(),
        "every row skipped above must be answered here"
    );
    common::assert_no_failures(recorded.len(), failures, "extended action parses");
}

#[test]
fn the_verdict_parser_answers_its_recorded_cases() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["extract_verdict_details"].as_array().expect("rows");
    assert!(recorded.len() >= 4, "the verdict grid must stay wide");
    let mut failures = Vec::new();
    for case in recorded {
        let key = case["key"].as_str().expect("key");
        let raw = case["raw"].as_str().expect("raw");
        let actual = match lattice_agent_parse::parse::action::extract_verdict_details(raw) {
            Ok((action, repairs)) => json!({
                "key": key, "raw": raw, "ok": true,
                "action": Value::Object(action), "repairs": repairs,
            }),
            Err(error) => json!({
                "key": key, "raw": raw, "ok": false,
                "error": loop_normalize(&json!(error.0), "<none>"),
            }),
        };
        let expected = Value::Object(
            case.as_object()
                .expect("row")
                .iter()
                .filter(|(field, _)| field.as_str() != "why")
                .map(|(field, value)| (field.clone(), value.clone()))
                .collect(),
        );
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!("{key}: {actual} != {expected}"));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "verdict parses");
}

#[test]
fn every_recorded_plan_normalizes_the_way_python_normalized_it() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["normalize_plan"].as_array().expect("rows");
    assert!(recorded.len() >= 20);
    let mut failures = Vec::new();
    for case in recorded {
        let (plan, fixes) = lattice_agent::kernel::plan::normalize_plan(
            &case["plan"],
            case["message"].as_str().unwrap_or(""),
        );
        let actual = json!({"normalized": Value::Object(plan), "fixes": fixes});
        let expected = json!({"normalized": case["normalized"], "fixes": case["fixes"]});
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!("{}: {actual} != {expected}", case["key"]));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "plan normalizations");
}

#[test]
fn the_two_inferences_answer_the_recorded_requests() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["inference"].as_array().expect("rows");
    let mut failures = Vec::new();
    for case in recorded {
        let message = case["message"].as_str().expect("message");
        let actual = json!({
            "message": message,
            "file_target": lattice_agent_parse::parse::inference::infer_file_target(message),
            "manifest": lattice_agent_parse::parse::inference::infer_project_manifest(message),
        });
        if canonical(&actual) != canonical(case) {
            failures.push(format!("{message:?}: {actual} != {case}"));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "inferences");
}

#[test]
fn the_transcript_helpers_read_the_recorded_transcripts_the_same_way() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["transcript_helpers"].as_array().expect("rows");
    let mut failures = Vec::new();
    for case in recorded {
        let transcript = case["transcript"].as_array().expect("transcript").clone();
        let message = case["message"].as_str().expect("message");
        let actual = json!({
            "files_written": files_written(&transcript, &actions()),
            "artifact_checklist": artifact_checklist(&transcript, &actions()),
            "requirement_coverage": requirement_coverage(message, &transcript, &actions()),
            "compact_window_2": compact_transcript(&transcript, 2, 40),
        });
        let expected = json!({
            "files_written": case["files_written"],
            "artifact_checklist": case["artifact_checklist"],
            "requirement_coverage": case["requirement_coverage"],
            "compact_window_2": case["compact_window_2"],
        });
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!("{}: {actual} != {expected}", case["key"]));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "transcript helpers");
}

#[test]
fn truncation_and_learning_filters_match_their_recorded_answers() {
    let helpers = loop_golden("helpers.json");
    for case in helpers["truncate_strings"].as_array().expect("rows") {
        let limit = case["limit"].as_u64().expect("limit") as usize;
        assert_eq!(
            canonical(&truncate_strings(&case["value"], limit)),
            canonical(&case["truncated"]),
            "{}",
            case["key"]
        );
    }
    for case in helpers["filter_learnings"].as_array().expect("rows") {
        let input = case["input"].as_array().expect("input");
        assert_eq!(
            canonical(&json!(lattice_agent::kernel::transcript::filter_learnings(
                input
            ))),
            canonical(&case["kept"]),
            "{input:?}"
        );
    }
    let budgets = &helpers["budgets"];
    let phase = PhaseBudgets::default();
    assert_eq!(budgets["phase"]["plan_tokens"], phase.plan_tokens);
    assert_eq!(budgets["phase"]["execute_tokens"], phase.execute_tokens);
    assert_eq!(budgets["phase"]["verify_tokens"], phase.verify_tokens);
    assert_eq!(budgets["phase"]["memory_tokens"], phase.memory_tokens);
    let transcript = TranscriptBudget::default();
    assert_eq!(budgets["transcript"]["window"], transcript.window);
    assert_eq!(
        budgets["transcript"]["result_chars"],
        transcript.result_chars
    );
    assert_eq!(
        budgets["transcript"]["verify_chars"],
        transcript.verify_chars
    );
}

#[test]
fn the_run_store_contract_round_trips_the_recorded_contexts() {
    let mut failures = Vec::new();
    let recorded = cases("run_store.json");
    for case in &recorded {
        if let Some(serialized) = case.get("serialized") {
            let restored = AgentRunContext::restore(serialized);
            let actual = loop_normalize(&restored.serialize(), "<none>");
            if canonical(&actual) != canonical(&case["round_trip"]) {
                failures.push(format!(
                    "{}: {actual} != {}",
                    case["key"], case["round_trip"]
                ));
            }
        }
        if let Some(payload) = case.get("payload") {
            let actual = loop_normalize(&AgentRunContext::restore(payload).serialize(), "<none>");
            if canonical(&actual) != canonical(&case["restored"]) {
                failures.push(format!("{}: {actual} != {}", case["key"], case["restored"]));
            }
        }
    }
    common::assert_no_failures(recorded.len(), failures, "run store round trips");
}

#[tokio::test]
async fn the_verdict_mapping_reaches_the_recorded_states() {
    let dir = scratch("verification");
    let workspace = Workspace::new(dir.join("agent_workspace")).expect("workspace");
    let server = start_replay_worker(workspace.root()).await;
    let root = workspace.root().display().to_string();
    let recorded = cases("verification.json");
    let mut failures = Vec::new();
    let mut checked = 0usize;

    for case in &recorded {
        let script: Vec<String> = match case["verdict"].as_str() {
            Some("never_parses") => vec!["prose".into(), "still prose".into()],
            Some("strict_retry_recovers") => vec![
                "prose".into(),
                r#"{"action": "v", "verdict": "PASS", "next_state": "DONE", "reason": "r"}"#.into(),
            ],
            _ => vec![json!({
                "action": "verdict",
                "verdict": case["verdict"],
                "next_state": case["next_state"],
                "reason": "because",
                "corrections": ["be specific"],
                "confidence": 0.5,
            })
            .to_string()],
        };
        server.worker.push_completions(&script);

        let mut runtime = Runtime::new(loop_deps(&server, workspace.clone()));
        let mut ctx = AgentRunContext::new();
        ctx.retry_count = case["retry_count"].as_u64().unwrap_or(0) as u32;
        ctx.transcript = vec![if case["evidence"] == json!(true) {
            json!({"state": "EXECUTING", "action": "write_file", "args": {"path": "index.html"},
                   "result": {"path": "index.html", "bytes": 4}})
        } else {
            json!({"state": "EXECUTING", "action": "final", "thoughts": "t"})
        }];
        let request = loop_request(case["message"].as_str().expect("message"));
        runtime.verify(&mut ctx, &request).await.expect("verify");

        let actual = json!({
            "final_state": ctx.state.as_str(),
            "final_message": ctx.final_message,
            "retry_count_after": ctx.retry_count,
            "transcript": loop_normalize(&Value::Array(ctx.transcript.clone()), &root),
        });
        let expected = json!({
            "final_state": case["final_state"],
            "final_message": case["final_message"],
            "retry_count_after": case["retry_count_after"],
            "transcript": case["transcript"],
        });
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!(
                "{}/{}/evidence={}/retry={}: {actual} != {expected}",
                case["verdict"], case["next_state"], case["evidence"], case["retry_count"]
            ));
        }
        checked += 1;
    }
    common::assert_no_failures(checked, failures, "verdict mappings");
    assert!(checked >= 88, "the mapping grid must stay wide");
}

async fn replay(case: &Value) -> (Value, Value) {
    let key = case["key"].as_str().expect("key");
    let dir = scratch(key);
    let workspace = Workspace::new(dir.join("agent_workspace")).expect("workspace");
    let root = workspace.root().display().to_string();
    for (name, body) in case["seed"].as_object().expect("seed") {
        let target = workspace.root().join(name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).expect("seed dir");
        }
        std::fs::write(&target, body.as_str().unwrap_or("")).expect("seed file");
    }

    let server = start_replay_worker(workspace.root()).await;
    let script: Vec<String> = case["scripted_llm"]
        .as_array()
        .expect("script")
        .iter()
        .map(|text| text.as_str().unwrap_or_default().to_string())
        .collect();
    server.worker.push_completions(&script);
    server
        .worker
        .load_tool_calls(&case["tool_calls"].as_array().cloned().unwrap_or_default());

    let proposals = std::sync::Arc::new(PinnedProposalStore::new(dir.join("data")));
    let recorded_id = case["governor_verdict"]["proposal"]["id"].as_str();
    if let Some(id) = recorded_id {
        proposals.pin(id);
    }
    let mut runtime = Runtime::new(loop_deps_with(
        &server,
        workspace.clone(),
        std::sync::Arc::clone(&proposals)
            as std::sync::Arc<dyn lattice_governance_core::proposals::ProposalStore>,
    ));
    let request = loop_request(case["message"].as_str().expect("message"));
    let mut ctx = AgentRunContext::new();
    ctx.permission_mode = case["mode"].as_str().map(String::from);
    ctx.state = AgentState::Planning;
    ctx.state_history.push(ctx.state.as_str().to_string());
    runtime.plan(&mut ctx, &request).await.expect("plan");
    let requirements = runtime.approval_requirements(&ctx, &request);
    let paused = requirements["requires_approval"] == json!(true);
    if paused {
        ctx.state_history
            .push(AgentState::WaitingApproval.as_str().to_string());
    } else {
        runtime.approve(&mut ctx, &request, false);
        runtime
            .run_to_completion(&mut ctx, &request)
            .await
            .expect("run");
    }

    let actual = json!({
        "paused": paused,
        "approval_requirements": loop_normalize(&requirements, &root),
        "final_state": ctx.state.as_str(),
        "final_message": loop_normalize(&json!(ctx.final_message), &root),
        "state_history": ctx.state_history,
        "transcript": loop_normalize(&Value::Array(ctx.transcript.clone()), &root),
        "rollback_log": loop_normalize(&Value::Array(ctx.rollback_log.clone()), &root),
        "loop": ctx.trace.summary(),
        "audit": audit_of(&runtime, &root),
        "unused_script": server.worker.remaining_completions(),
    });
    let expected = json!({
        "paused": case["paused"],
        "approval_requirements": case["approval_requirements"],
        "final_state": case["final_state"],
        "final_message": case["final_message"],
        "state_history": case["state_history"],
        "transcript": case["transcript"],
        "rollback_log": case["rollback_log"],
        "loop": case["loop"],
        "audit": case["audit"],
        "unused_script": case["unused_script"],
    });
    let dispatched: Vec<Value> = server
        .worker
        .observed_calls()
        .iter()
        .map(|call| loop_normalize(call, &root))
        .collect();
    let recorded_calls: Vec<Value> = case["tool_calls"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|call| json!({"tool": call["tool"], "args": call["args"]}))
        .collect();
    assert_eq!(
        canonical(&json!(dispatched)),
        canonical(&json!(recorded_calls)),
        "{key}: the dispatched tool calls differ"
    );
    let staged = proposals.staged();
    let expected_staged =
        usize::from(case["governor_verdict"]["decision"].as_str() == Some("proposed"));
    assert_eq!(staged.len(), expected_staged, "{key}: staged proposals");
    if let Some(item) = staged.first() {
        assert_eq!(item["source"], json!("change_proposal"), "{key}");
        assert_eq!(item["status"], json!("pending"), "{key}");
        assert!(item["payload"]["diff"].is_array(), "{key}: staged a diff");
    }
    (actual, expected)
}

#[tokio::test]
async fn every_recorded_trajectory_replays_identically() {
    let recorded = cases("trajectories.json");
    assert!(recorded.len() >= 9, "the scenario set must stay wide");
    let mut failures = Vec::new();
    for case in &recorded {
        let (actual, expected) = replay(case).await;
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!(
                "{}:\n  native: {actual}\n  python: {expected}",
                case["key"]
            ));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "trajectories");
}

#[tokio::test]
async fn the_trajectories_between_them_reach_every_terminal_state() {
    let states: BTreeSet<String> = cases("trajectories.json")
        .iter()
        .map(|case| case["final_state"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(
        states.is_superset(
            &["DONE", "FAILED", "NEEDS_REVIEW", "WAITING_APPROVAL"]
                .into_iter()
                .map(String::from)
                .collect()
        ),
        "{states:?}"
    );
}

#[test]
fn the_document_targets_resolve_to_the_recorded_paths() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["document_targets"].as_array().expect("rows");
    let mut failures = Vec::new();
    for case in recorded {
        let tool = case["tool"].as_str().expect("tool");
        let filename = case["filename"].as_str().expect("filename");
        let actual = json!({
            "tool": tool,
            "filename": filename,
            "target": lattice_agent::tools::documents::document_output_target(tool, filename),
        });
        if canonical(&actual) != canonical(case) {
            failures.push(format!("{tool}/{filename:?}: {actual} != {case}"));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "document targets");
}

fn profile_row(case: &Value) -> (Value, Value) {
    let model_id = case["model_id"].as_str();
    let override_name = case["override"].as_str().expect("override");
    let profile = lattice_agent::kernel::profile::profile_with_override(model_id, override_name);
    let actual = json!({
        "override": override_name,
        "model_id": model_id,
        "size_b": lattice_agent::kernel::profile::model_size_b(model_id.unwrap_or("")),
        "profile": {
            "name": profile.name,
            "transcript_window": profile.transcript_window,
            "parse_failure_budget": profile.parse_failure_budget,
            "escalate_after": profile.escalate_after,
            "direct_path_fallback": profile.direct_path_fallback,
        },
    });
    let expected = Value::Object(
        case.as_object()
            .expect("row")
            .iter()
            .filter(|(field, _)| field.as_str() != "why")
            .map(|(field, value)| (field.clone(), value.clone()))
            .collect(),
    );
    (actual, expected)
}

#[test]
fn the_agent_profile_dial_picks_the_recorded_profile() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["agent_profiles"].as_array().expect("rows");
    let mut failures = Vec::new();
    for case in recorded {
        let (actual, expected) = profile_row(case);
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!("{}: {actual} != {expected}", case["model_id"]));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "agent profiles");
}

#[test]
fn the_effective_size_rows_pick_the_profile_their_model_actually_needs() {
    let helpers = loop_golden("helpers.json");
    let recorded = helpers["agent_profiles_extended"].as_array().expect("rows");
    assert!(recorded.len() >= 6, "the extension grid must stay wide");
    let mut failures = Vec::new();
    for case in recorded {
        let (actual, expected) = profile_row(case);
        if canonical(&actual) != canonical(&expected) {
            failures.push(format!("{}: {actual} != {expected}", case["model_id"]));
        }
    }
    common::assert_no_failures(recorded.len(), failures, "extended agent profiles");
}

#[test]
fn the_manifest_pins_the_compact_profile_boundary() {
    let manifest = loop_golden("manifest.json");
    assert_eq!(
        manifest["constants"]["compact_max_params_b"]
            .as_f64()
            .expect("compact_max_params_b"),
        lattice_agent::kernel::profile::COMPACT_MAX_PARAMS_B,
    );
}
