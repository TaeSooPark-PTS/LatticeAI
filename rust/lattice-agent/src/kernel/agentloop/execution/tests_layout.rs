use super::layout::{
    checkpoint_fold, is_action_step, turns_with_recordings, ExecutorLayout,
    CHECKPOINT_TARGET_PERCENT, CHECKPOINT_TRIGGER_PERCENT, NEXT_STEP,
};
use std::collections::BTreeMap;

use super::prompt::ExecutorFrame;
use super::tests::{write_action, FINAL};
use super::*;
use crate::kernel::agentloop::harness::harness;
use crate::kernel::state::SentTurn;

fn read_action(path: &str) -> String {
    json!({"thoughts": "check it", "action": "read_file", "args": {"path": path}}).to_string()
}

fn execute_bodies(calls: &[Value]) -> Vec<Value> {
    calls
        .iter()
        .filter(|call| call["seam"] == json!("llm"))
        .map(|call| call["body"].clone())
        .filter(|body| {
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains(NEXT_STEP))
        })
        .collect()
}

fn messages_of(body: &Value) -> Vec<(String, String)> {
    let mut out = vec![(
        "system".to_string(),
        body["context"].as_str().unwrap_or_default().to_string(),
    )];
    for turn in body["history"].as_array().into_iter().flatten() {
        out.push((
            turn["role"].as_str().unwrap_or_default().to_string(),
            turn["content"].as_str().unwrap_or_default().to_string(),
        ));
    }
    out.push((
        "user".to_string(),
        body["message"].as_str().unwrap_or_default().to_string(),
    ));
    out
}

fn strictly_extends(before: &[(String, String)], after: &[(String, String)]) -> bool {
    after.len() > before.len() && after[..before.len()] == before[..]
}

fn frame(policy: &str) -> ExecutorFrame {
    ExecutorFrame {
        policy: policy.into(),
        session: "\n\n[LANGUAGE HINT: en]\nWorkspace root: /ws\n\nPLAN:\n{}".into(),
        request: "\n\nUser request: do the work".into(),
        corrections: String::new(),
        written: String::new(),
        history: Vec::new(),
    }
}

fn step(index: usize, bytes: usize) -> Value {
    json!({
        "state": "EXECUTING",
        "action": "read_file",
        "thoughts": format!("step {index}"),
        "args": {"path": format!("f{index}.md")},
        "result": {"content": "x".repeat(bytes)},
    })
}

#[tokio::test]
async fn every_unfolded_execute_turn_extends_the_previous_request() {
    let mut harness = harness(&[
        &write_action("notes/a.md", "alpha"),
        &read_action("notes/a.md"),
        &write_action("notes/b.md", "beta"),
        &read_action("notes/b.md"),
        FINAL,
    ])
    .await;
    harness.runtime.deps.executor_layout = ExecutorLayout::Replay;
    harness.request.message = "notes/a.md와 notes/b.md를 만들고 읽어서 확인해줘".into();
    let mut ctx = harness.context();
    ctx.state = AgentState::Executing;
    harness
        .runtime
        .execute(&mut ctx, &harness.request)
        .await
        .expect("worker");

    let calls = harness.worker.calls.lock().expect("lock").clone();
    let bodies = execute_bodies(&calls);
    assert!(bodies.len() >= 4, "{} execute turns", bodies.len());
    assert!(
        bodies[0].get("history").is_none(),
        "the first turn has nothing to replay"
    );
    let turns: Vec<Vec<(String, String)>> = bodies.iter().map(messages_of).collect();
    for pair in turns.windows(2) {
        assert!(
            strictly_extends(&pair[0], &pair[1]),
            "{:#?}\n---\n{:#?}",
            pair[0],
            pair[1]
        );
    }
    for later in &turns[1..] {
        assert_eq!(
            later[0], turns[0][0],
            "the executor rules stay byte-identical"
        );
        assert_eq!(
            later[1], turns[1][1],
            "the session turn stays byte-identical"
        );
        let roles: Vec<&str> = later.iter().map(|(role, _)| role.as_str()).collect();
        for pair in roles[1..].windows(2) {
            assert_ne!(pair[0], pair[1], "roles alternate: {roles:?}");
        }
        assert_eq!(roles.last(), Some(&"user"));
    }
    let last = turns.last().expect("a last turn");
    assert!(last
        .last()
        .expect("tail")
        .1
        .contains("Files written by this run so far"));
    let replayed: Vec<&str> = last
        .iter()
        .filter(|(role, _)| role == "assistant")
        .map(|(_, text)| text.as_str())
        .collect();
    assert_eq!(
        replayed,
        [
            write_action("notes/a.md", "alpha").as_str(),
            read_action("notes/a.md").as_str(),
            write_action("notes/b.md", "beta").as_str(),
            read_action("notes/b.md").as_str(),
        ],
        "the model's own replies are replayed byte for byte"
    );
    assert!(last
        .iter()
        .any(|(role, text)| role == "user" && text.starts_with("Observation: ")));
    assert!(harness.root.join("notes/b.md").exists());
}

#[tokio::test]
async fn stable_layout_keeps_the_session_and_observations_without_replaying_instructions() {
    let mut harness = harness(&[&read_action("existing.txt"), FINAL]).await;
    harness.runtime.deps.executor_layout = ExecutorLayout::Stable;
    let mut ctx = harness.context();
    ctx.state = AgentState::Executing;
    harness
        .runtime
        .execute(&mut ctx, &harness.request)
        .await
        .expect("worker");
    let calls = harness.worker.calls.lock().expect("lock");
    let bodies = execute_bodies(&calls);
    assert!(ctx.executor_sent.is_empty());
    let first = messages_of(&bodies[0]);
    let second = messages_of(&bodies[1]);
    assert_eq!(first[0], second[0]);
    assert_eq!(
        first[1].1.strip_suffix(&format!("\n\n{NEXT_STEP}")),
        Some(second[1].1.as_str())
    );
    assert!(second
        .last()
        .expect("current turn")
        .1
        .starts_with("Observation: "));
}

#[tokio::test]
async fn the_legacy_switch_sends_the_single_context_the_loop_sent_before() {
    let mut harness = harness(&[&write_action("notes/a.md", "alpha"), FINAL]).await;
    harness.runtime.deps.executor_layout = ExecutorLayout::Legacy;
    let mut ctx = harness.context();
    ctx.state = AgentState::Executing;
    let expected = harness.runtime.executor_context(
        &ctx,
        &harness.request,
        lattice_agent_parse::profile::STANDARD,
    );
    harness
        .runtime
        .execute(&mut ctx, &harness.request)
        .await
        .expect("worker");
    let calls = harness.worker.calls.lock().expect("lock").clone();
    let bodies = execute_bodies(&calls);
    assert!(ctx.executor_sent.is_empty());
    assert!(bodies.len() >= 2);
    assert_eq!(bodies[0]["context"], json!(expected));
    for body in &bodies {
        assert_eq!(body["message"], json!(NEXT_STEP));
        assert!(body.get("history").is_none());
        assert!(body["context"]
            .as_str()
            .is_some_and(|text| text.contains("Execution transcript:")));
    }
}

#[test]
fn the_flag_only_selects_legacy_for_one() {
    assert_eq!(ExecutorLayout::from_flag(Some("1")), ExecutorLayout::Legacy);
    assert_eq!(
        ExecutorLayout::from_flag(Some(" 1 ")),
        ExecutorLayout::Legacy
    );
    assert_eq!(ExecutorLayout::from_flag(Some("0")), ExecutorLayout::Stable);
    assert_eq!(ExecutorLayout::from_flag(None), ExecutorLayout::Stable);
    assert_eq!(ExecutorLayout::default(), ExecutorLayout::Stable);
    assert_eq!(
        ExecutorLayout::from_flags(None, Some("1")),
        ExecutorLayout::Replay
    );
    assert_eq!(
        ExecutorLayout::from_flags(Some("1"), Some("1")),
        ExecutorLayout::Legacy
    );
}

#[test]
fn parse_errors_and_notes_are_never_replayed_as_the_models_own_actions() {
    assert!(is_action_step(
        &json!({"state": "EXECUTING", "action": "read_file"})
    ));
    assert!(!is_action_step(
        &json!({"state": "EXECUTING", "action": "parse_error"})
    ));
    assert!(!is_action_step(
        &json!({"state": "EXECUTING", "action": ""})
    ));
    assert!(!is_action_step(
        &json!({"state": "VERIFYING", "action": "read_file"})
    ));
    let transcript = vec![
        json!({"state": "PLANNING", "note": "planned"}),
        step(1, 10),
        json!({"state": "EXECUTING", "action": "parse_error", "error": "bad json"}),
        step(2, 10),
    ];
    let turns = turns_with_recordings(
        &frame("Rules"),
        &transcript,
        &BTreeMap::new(),
        700,
        1_000_000,
    );
    let roles: Vec<&str> = turns.history.iter().map(|turn| turn.role_name()).collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant"]);
    assert!(turns.history[0].content.starts_with("[LANGUAGE HINT: en]"));
    assert!(turns.history[0].content.contains("Note: {"));
    assert!(turns.history[2].content.contains("parse_error"));
    assert!(turns.history[2].content.starts_with("Observation: {"));
    assert!(turns.message.ends_with(NEXT_STEP));
    assert_eq!(turns.folded, 0);
}

#[test]
fn the_checkpoint_folds_at_least_half_and_lands_under_the_target() {
    let unit = [100usize; 10];
    let summary = [10usize; 10];
    assert_eq!(checkpoint_fold(0, &unit[..7], &summary[..7], 1_000), 0);
    let fold = checkpoint_fold(0, &unit[..8], &summary[..8], 1_000);
    assert!(fold >= 4, "folded {fold}");
    let active: usize = unit[fold..8].iter().sum();
    let folded: usize = summary[..fold].iter().sum();
    assert!(active + folded <= 1_000 * CHECKPOINT_TARGET_PERCENT / 100);
    assert_eq!(checkpoint_fold(0, &unit[..9], &summary[..9], 1_000), fold);
    assert_eq!(checkpoint_fold(0, &[5_000], &[10], 1_000), 0);
    assert_eq!(checkpoint_fold(0, &[5_000, 5_000], &[10, 10], 1_000), 1);
    const { assert!(CHECKPOINT_TARGET_PERCENT < CHECKPOINT_TRIGGER_PERCENT) };
}

#[test]
fn a_long_run_breaks_its_prefix_only_at_checkpoints_and_stays_inside_the_budget() {
    let budget = 6_000;
    let mut transcript = Vec::new();
    let mut sent = BTreeMap::new();
    let mut previous: Option<super::layout::ExecutorTurns> = None;
    let mut breaks = 0;
    for index in 0..40 {
        let asked = turns_with_recordings(&frame("Rules"), &transcript, &sent, 700, budget);
        sent.insert(
            transcript.len(),
            SentTurn {
                tail: asked.tail.clone(),
                reply: Some(format!("{{\"action\":\"read_file\",\"step\":{index}}}")),
            },
        );
        transcript.push(step(index, 300));
        let turns = turns_with_recordings(&frame("Rules"), &transcript, &sent, 700, budget);
        let size = turns.system.len()
            + turns
                .history
                .iter()
                .map(|turn| turn.content.len())
                .sum::<usize>()
            + turns.message.len();
        assert!(size <= budget, "step {index}: {size} chars");
        if let Some(before) = &previous {
            let kept = before.history.len();
            let extended = turns.history.len() > kept
                && turns.history[..kept] == before.history[..]
                && before.message == turns.history[kept].content;
            if !extended {
                breaks += 1;
                assert!(
                    turns.folded > before.folded,
                    "step {index} broke without a checkpoint"
                );
                assert!(turns.history[0]
                    .content
                    .contains("Earlier steps, summarized at a checkpoint:"));
            }
        }
        previous = Some(turns);
    }
    let last = previous.expect("turns");
    assert!(last.folded > 0);
    assert!(
        (2..=10).contains(&breaks),
        "{breaks} prefix breaks in 40 steps"
    );
}

#[test]
fn a_recorded_turn_replays_the_exact_request_and_reply() {
    let mut sent = BTreeMap::new();
    let first = turns_with_recordings(&frame("Rules"), &[], &sent, 700, 1_000_000);
    assert!(first.history.is_empty());
    assert!(first.message.ends_with(&first.tail));
    sent.insert(
        0,
        SentTurn {
            tail: first.tail.clone(),
            reply: Some("{\"thoughts\": \"look\", \"action\": \"read_file\"}".into()),
        },
    );
    let mut later_frame = frame("Rules");
    later_frame.written = "\n\nFiles written by this run so far: a.md".into();
    let second = turns_with_recordings(&later_frame, &[step(0, 20)], &sent, 700, 1_000_000);
    assert_eq!(second.history[0].content, first.message);
    assert_eq!(
        second.history[1].content,
        "{\"thoughts\": \"look\", \"action\": \"read_file\"}"
    );
    assert!(second.message.ends_with("a.md"));
    assert_ne!(second.tail, first.tail);
    sent.insert(
        0,
        SentTurn {
            tail: first.tail.clone(),
            reply: None,
        },
    );
    let normalized = turns_with_recordings(&later_frame, &[step(0, 20)], &sent, 700, 1_000_000);
    assert!(normalized.history[1]
        .content
        .starts_with("{\"thoughts\":\"step 0\""));
    assert_eq!(normalized.history[0].content, first.message);
}
