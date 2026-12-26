use std::path::Path;

use lattice_auth::step_proof::{
    check, view, Actor, Observed, Outcome, ProofReport, RunProof, StepClaim, StepEnd,
};
use lattice_auth::TrustLabel;
use rusqlite::Connection;
use serde_json::{json, Value};

const WHO: Actor<'_> = Actor {
    user_email: Some("owner@example.com"),
    workspace_id: Some("personal"),
    source: "agent",
};

fn claim(tool: &str) -> StepClaim {
    StepClaim {
        tool: tool.into(),
        tier: "A3",
        origin: TrustLabel::UserDirect,
        approval: "person".into(),
        policy: json!({"risk": "write", "api_key": "sk-never-stored"}),
        args_hash: "a".repeat(64),
        evidence_hash: Some("b".repeat(64)),
        before: Observed {
            subject: Some("보고서.txt".into()),
            state: Some("absent".into()),
        },
    }
}

fn end(holds: Option<bool>) -> StepEnd {
    StepEnd {
        outcome: Outcome::Done,
        result_hash: Some("c".repeat(64)),
        after: Observed::default(),
        holds,
    }
}

fn run(dir: &Path, id: &str, steps: usize) -> Vec<Value> {
    let run = RunProof::new(id);
    for _ in 0..steps {
        run.begin(dir, &claim("write_file"), WHO).unwrap();
        run.end(dir, &end(Some(true)), WHO).unwrap();
    }
    assert_eq!(run.steps(), steps as u64);
    proofs(&view(dir, id).unwrap())
}

fn proofs(view: &Value) -> Vec<Value> {
    let records = view["records"].as_array().unwrap();
    records
        .iter()
        .map(|record| record["proof"].clone())
        .collect()
}

#[test]
fn the_records_of_a_run_can_be_checked_without_the_application() {
    let dir = tempfile::tempdir().unwrap();
    let records = run(dir.path(), "run-1", 3);
    run(dir.path(), "run-2", 1);
    let whole = ProofReport {
        steps: 3,
        ..ProofReport::default()
    };
    assert_eq!(check("run-1", &records), whole);
    assert!(!records[0].to_string().contains("sk-never-stored"));
    let seen = view(dir.path(), "run-1").unwrap();
    assert_eq!(
        (&seen["intact"], &seen["complete"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(seen["chain"]["events"], 8);

    assert_eq!(check("run-2", &records).broken_at, Some(1));
    for gone in 0..5 {
        let mut short = records.clone();
        short.remove(gone);
        let report = check("run-1", &short);
        assert!(report.broken_at.is_some(), "record {gone}");
    }
    let mut cut = records.clone();
    cut.pop();
    assert!(!check("run-1", &cut).is_whole());
    let mut swapped = records.clone();
    swapped.swap(1, 3);
    assert_eq!(check("run-1", &swapped).broken_at, Some(2));
    for (at, field, value) in [
        (2, "/step/approval", json!("nobody")),
        (2, "/step/policy/risk", json!("read")),
        (2, "/step/evidence_hash", json!("d".repeat(64))),
        (3, "/step/after/state", json!("absent")),
        (3, "/step/holds", json!(false)),
    ] {
        let mut changed = records.clone();
        *changed[at].pointer_mut(field).unwrap() = value;
        assert_eq!(check("run-1", &changed).broken_at, Some(at as u64 + 1));
    }
}

#[test]
fn an_edit_of_the_stored_chain_shows_in_every_run() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), "run-1", 1);
    run(dir.path(), "run-2", 1);
    let store = lattice_auth::audit_sqlite::sqlite_path(dir.path());
    Connection::open(store)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER audit_events_no_update;
             UPDATE audit_events SET detail_json = replace(detail_json, 'person', 'nobody')
             WHERE rowid = 1;",
        )
        .unwrap();
    let first = view(dir.path(), "run-1").unwrap();
    assert_eq!(
        (&first["intact"], &first["steps"]),
        (&json!(false), &json!(1))
    );
    assert_eq!(view(dir.path(), "run-2").unwrap()["intact"], false);
}

#[test]
fn no_step_starts_before_the_end_of_the_last_one_is_known() {
    let dir = tempfile::tempdir().unwrap();
    let cut_off = RunProof::new("run-1");
    assert!(cut_off.end(dir.path(), &end(None), WHO).is_err());
    cut_off.begin(dir.path(), &claim("click"), WHO).unwrap();
    assert!(cut_off.begin(dir.path(), &claim("click"), WHO).is_err());
    let left = view(dir.path(), "run-1").unwrap();
    assert_eq!(
        (&left["intact"], &left["unfinished"]),
        (&json!(true), &json!(1))
    );

    let again = RunProof::resume(dir.path(), "run-1", WHO).unwrap();
    again.begin(dir.path(), &claim("click"), WHO).unwrap();
    again.end(dir.path(), &end(Some(false)), WHO).unwrap();
    let seen = view(dir.path(), "run-1").unwrap();
    assert_eq!(seen["intact"], true);
    assert_eq!(seen["complete"], false);
    let counted = [&seen["steps"], &seen["unfinished"], &seen["unmet"]];
    assert_eq!(counted, [&json!(2), &json!(1), &json!(1)]);
    assert_eq!(seen["records"][1]["proof"]["step"]["outcome"], "unknown");
}
