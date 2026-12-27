use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::http::HeaderMap;
use lattice_auth::governance::proposals::{NewReviewItem, ProposalStore};
use lattice_auth::{AuthConfig, AuthState, Identity};
use lattice_platform::review_queue::GovernanceState;
use lattice_platform::workspaceos::workspace::WorkspaceOsStore;
use lattice_platform_agent::governance::change_proposals;
use serde_json::json;

fn test_governance() -> (
    tempfile::TempDir,
    GovernanceState,
    Arc<AtomicUsize>,
    Identity,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let data_dir = dir.path().join("data");
    let agent_root = dir.path().join("agent_workspace");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&agent_root).unwrap();

    let sink_count = Arc::new(AtomicUsize::new(0));
    let sink_clone = Arc::clone(&sink_count);
    let store = Arc::new(WorkspaceOsStore::open(&data_dir).with_event_sink(Arc::new(
        move |_event| {
            sink_clone.fetch_add(1, Ordering::SeqCst);
        },
    )));
    let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), Some(&data_dir)));
    let user = auth.require_user(&HeaderMap::new()).expect("local owner");
    let state = GovernanceState::with_store(auth, store, &agent_root, None);
    (dir, state, sink_count, user)
}

#[tokio::test]
async fn folder_reorganization_stages_one_click_undo_and_rolls_back_cleanly() {
    let (_dir, state, sink_count, user) = test_governance();
    let inbox = state.agent_root.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    std::fs::write(
        inbox.join("rfc.md"),
        "# Architecture RFC
",
    )
    .unwrap();
    std::fs::write(
        inbox.join("budget.csv"),
        "item,cost
gpu,120
",
    )
    .unwrap();

    let created = state
        .create(&NewReviewItem {
            title: "폴더 정리 제안: inbox".into(),
            summary: "주제별 하위 폴더로 이동".into(),
            source: "change_proposal".into(),
            kind: "folder_reorganization".into(),
            payload: json!({
                "root": "inbox",
                "moves": [
                    {"source": "rfc.md", "target": "topics/architecture/rfc.md"},
                    {"source": "budget.csv", "target": "topics/finance/budget.csv"}
                ]
            }),
            provenance: json!({"proposed_by": "workspace_organizer"}),
            user_email: None,
            workspace_id: Some("personal".into()),
        })
        .expect("stage reorganization proposal");

    assert_eq!(sink_count.load(Ordering::SeqCst), 1);

    let forward_id = created["id"].as_str().expect("forward proposal id");
    let applied = change_proposals::apply_proposal(&state, forward_id, &user, Some("personal"))
        .await
        .expect("apply forward reorganization");

    assert_eq!(applied["applied"], json!(true));
    assert!(!inbox.join("rfc.md").exists());
    assert!(inbox.join("topics/architecture/rfc.md").is_file());
    assert!(inbox.join("topics/finance/budget.csv").is_file());

    let undo_id = applied["undo_proposal_id"]
        .as_str()
        .expect("auto-staged undo_proposal_id")
        .to_string();
    assert_eq!(
        applied["item"]["provenance"]["undo_proposal_id"],
        json!(undo_id)
    );
    assert_eq!(applied["moves"]["undo_proposal_id"], json!(undo_id));

    let rolled_back = change_proposals::apply_proposal(&state, &undo_id, &user, Some("personal"))
        .await
        .expect("apply one-click undo proposal");
    assert_eq!(rolled_back["applied"], json!(true));
    assert!(rolled_back.get("undo_proposal_id").is_none());
    assert!(inbox.join("rfc.md").is_file());
    assert!(inbox.join("budget.csv").is_file());
    assert!(!inbox.join("topics/architecture/rfc.md").exists());
    assert!(!inbox.join("topics/finance/budget.csv").exists());

    let doc = state.store().load_state();
    let timeline = doc["timeline"].as_array().expect("timeline array");
    assert_eq!(timeline.len(), 4);
    assert_eq!(sink_count.load(Ordering::SeqCst), 4);
}

fn stage(state: &GovernanceState, kind: &str, payload: serde_json::Value) -> String {
    state
        .create(&NewReviewItem {
            title: "Edit".into(),
            summary: "Edit".into(),
            source: "change_proposal".into(),
            kind: kind.into(),
            payload,
            provenance: json!({}),
            user_email: None,
            workspace_id: Some("personal".into()),
        })
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .into()
}

#[tokio::test]
async fn failed_moves_do_not_count_and_only_completed_moves_can_be_undone() {
    let (_dir, state, _, user) = test_governance();
    let root = &state.agent_root;
    for name in ["a", "b", "blocked"] {
        std::fs::write(root.join(name), name).unwrap();
    }
    let bad = json!({"source":"a","target":"blocked/child"});
    let id = stage(&state, "folder_reorganization", json!({"moves":[bad]}));
    let result = change_proposals::apply_proposal(&state, &id, &user, Some("personal")).await;
    assert!(
        matches!(result,Err(change_proposals::ProposalConflict::Conflict(ref v)) if v["skipped"][0]["reason"]=="move_failed"),
        "{result:?}"
    );
    let id = stage(
        &state,
        "folder_reorganization",
        json!({"moves":[{"source":"b","target":"ok"},bad]}),
    );
    let result = change_proposals::apply_proposal(&state, &id, &user, Some("personal"))
        .await
        .unwrap();
    assert_eq!(result["moves"]["applied_count"], 1);
    assert_eq!(result["moves"]["skipped"][0]["reason"], "move_failed");
    assert!(root.join("a").is_file() && root.join("ok").is_file());
    let undo = result["undo_proposal_id"].as_str().unwrap();
    let result = change_proposals::apply_proposal(&state, undo, &user, Some("personal"))
        .await
        .unwrap();
    assert_eq!(result["moves"]["applied_count"], 1);
    assert!(root.join("b").is_file() && !root.join("ok").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn failed_file_operations_remain_pending_and_preserve_the_original_mode() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, state, _, user) = test_governance();
    let root = state.agent_root.join("scripts");
    std::fs::create_dir(&root).unwrap();
    let target = root.join("run");
    std::fs::write(&target, "old").unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o751)).unwrap();
    let path = "scripts/run";
    let update = stage(
        &state,
        "file_update",
        json!({"path":path,"new_content":"new"}),
    );
    let delete = stage(&state, "file_delete", json!({"path":path}));
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o555)).unwrap();
    let failed_write =
        change_proposals::apply_proposal(&state, &update, &user, Some("personal")).await;
    let failed_delete =
        change_proposals::apply_proposal(&state, &delete, &user, Some("personal")).await;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(failed_write.is_err() && failed_delete.is_err());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "old");
    change_proposals::apply_proposal(&state, &update, &user, Some("personal"))
        .await
        .unwrap();
    assert_eq!(
        std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o751
    );
    change_proposals::apply_proposal(&state, &delete, &user, Some("personal"))
        .await
        .unwrap();
    let missing = stage(&state, "file_delete", json!({"path":path}));
    assert!(
        change_proposals::apply_proposal(&state, &missing, &user, Some("personal"))
            .await
            .is_err()
    );
}
