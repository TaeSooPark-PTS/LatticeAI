#[allow(dead_code)]
mod review_queue_harness;

use std::sync::Arc;

use lattice_agent::kernel::policy::ToolPolicy;
use lattice_agent::tools::sandbox::Workspace;
use lattice_agent::{kernel::proposals::Governor, kernel::proposals::Verdict};
use lattice_auth::governance::proposals::{JsonProposalStore, NewReviewItem, ProposalStore};
use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_platform::review_queue::GovernanceState;
use review_queue_harness::Install;
use serde_json::{json, Value};

fn write_policy() -> ToolPolicy {
    ToolPolicy {
        risk: "write".into(),
        ..ToolPolicy::default()
    }
}

fn args(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().expect("object").clone()
}

#[tokio::test]
async fn a_loop_staged_proposal_is_listed_and_applied_by_the_review_center() {
    let install = Install::start().await;
    let workspace = Workspace::new(&install.agent_root).expect("workspace");
    std::fs::write(workspace.root().join("loop-staged.md"), "before\n").expect("seed");

    let other = install.gov.agent_root.join("loop-staged.md");
    std::fs::write(&other, "before\n").unwrap();
    let verdict = Governor {
        workspace: &workspace,
        store: &install.gov,
        user_email: Some("owner@lattice.test"),
        workspace_id: Some("personal"),
        conversation_id: Some("conv-loop"),
        formats: None,
    }
    .review(
        "write_file",
        &args(json!({"path": "loop-staged.md", "content": "after\n"})),
        &write_policy(),
    );
    let Verdict::Proposed { proposal, .. } = verdict else {
        panic!("an overwrite under strict must stage: {verdict:?}");
    };
    let item_id = proposal["id"].as_str().expect("id").to_string();
    assert_eq!(
        std::fs::read_to_string(workspace.root().join("loop-staged.md")).expect("read"),
        "before\n"
    );

    let listed = install
        .issue("GET", "/api/proposals", None, "session:owner")
        .await;
    assert_eq!(listed.status, 200, "{}", listed.body);
    let body: Value = serde_json::from_str(&listed.body).expect("json");
    let mine = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == json!(item_id))
        .unwrap_or_else(|| panic!("the staged proposal is not listed: {}", listed.body));
    assert_eq!(mine["source"], json!("change_proposal"));
    assert_eq!(mine["kind"], json!("file_update"));
    assert_eq!(mine["payload"]["path"], json!("loop-staged.md"));
    assert_eq!(mine["payload"]["new_content"], json!("after\n"));
    assert_eq!(
        mine["payload"]["diff"],
        json!([
            "--- a/loop-staged.md",
            "+++ b/loop-staged.md",
            "@@ -1 +1 @@",
            "-before",
            "+after"
        ])
    );
    assert_eq!(mine["provenance"]["proposed_by"], json!("agent"));
    assert_eq!(mine["provenance"]["conversation_id"], json!("conv-loop"));

    let approved = install
        .issue(
            "POST",
            &format!("/api/proposals/{item_id}/approve"),
            None,
            "session:owner",
        )
        .await;
    assert_eq!(approved.status, 200, "{}", approved.body);
    let applied: Value = serde_json::from_str(&approved.body).expect("json");
    assert_eq!(applied["applied"], json!(true));
    assert_eq!(applied["path"], json!("loop-staged.md"));
    assert_eq!(applied["item"]["status"], json!("approved"));
    assert_eq!(
        std::fs::read_to_string(workspace.root().join("loop-staged.md")).expect("read"),
        "after\n"
    );

    assert_eq!(std::fs::read_to_string(&other).unwrap(), "before\n");
    std::fs::write(&other, "after\n").unwrap();
    let delete = install.gov.create(&NewReviewItem {
        title:"delete".into(),summary:"delete".into(),source:"change_proposal".into(),kind:"file_delete".into(),
        payload:json!({"path":"loop-staged.md","base_exists":true,"base_sha256":lattice_base::runtime::sha256_text("after\n")}),
        provenance:json!({}),user_email:Some("owner@lattice.test".into()),workspace_id:Some("personal".into())
    }).unwrap();
    let id = delete["id"].as_str().unwrap();
    let deleted = install
        .issue(
            "POST",
            &format!("/api/proposals/{id}/approve"),
            None,
            "session:owner",
        )
        .await;
    assert_eq!(deleted.status, 200, "{}", deleted.body);
    assert!(!workspace.root().join("loop-staged.md").exists());
    assert_eq!(std::fs::read_to_string(other).unwrap(), "after\n");

    let again = install
        .issue(
            "POST",
            &format!("/api/proposals/{item_id}/approve"),
            None,
            "session:owner",
        )
        .await;
    assert_eq!(again.status, 400, "{}", again.body);
    assert_eq!(
        serde_json::from_str::<Value>(&again.body).expect("json")["detail"],
        json!("change proposal conflict (already_approved): loop-staged.md")
    );
}

#[tokio::test]
async fn a_proposal_staged_against_a_drifted_file_conflicts_with_both_shapes() {
    let install = Install::start().await;
    let workspace = Workspace::new(&install.agent_root).expect("workspace");
    std::fs::write(workspace.root().join("drifts.md"), "base\n").expect("seed");
    let staged = |content: &str| {
        Governor {
            workspace: &workspace,
            store: &install.gov,
            user_email: Some("owner@lattice.test"),
            workspace_id: Some("personal"),
            conversation_id: None,
            formats: None,
        }
        .review(
            "write_file",
            &args(json!({"path": "drifts.md", "content": content})),
            &write_policy(),
        )
    };
    let Verdict::Proposed {
        proposal: first, ..
    } = staged("first\n")
    else {
        panic!("must stage");
    };
    let Verdict::Proposed {
        proposal: second, ..
    } = staged("second\n")
    else {
        panic!("must stage");
    };
    std::fs::write(workspace.root().join("drifts.md"), "drifted\n").expect("drift");

    let review_center = install
        .issue(
            "POST",
            &format!(
                "/automation/reviews/{}/approve",
                first["id"].as_str().expect("id")
            ),
            None,
            "session:owner",
        )
        .await;
    assert_eq!(review_center.status, 409, "{}", review_center.body);
    let detail =
        serde_json::from_str::<Value>(&review_center.body).expect("json")["detail"].clone();
    assert_eq!(detail["error"], json!("change_proposal_conflict"));
    assert_eq!(detail["conflict"], json!(true));
    assert_eq!(detail["reason"], json!("file_modified_since_proposal"));
    assert_eq!(detail["path"], json!("drifts.md"));
    assert_eq!(detail["kind"], json!("file_update"));
    assert_eq!(
        detail["base_sha256"],
        json!(lattice_agent::kernel::proposals::sha256_text("base\n"))
    );
    assert_eq!(
        detail["current_sha256"],
        json!(lattice_agent::kernel::proposals::sha256_text("drifted\n"))
    );
    assert!(detail["rebase_hint"]
        .as_str()
        .expect("hint")
        .contains("거부"));

    let proposals = install
        .issue(
            "POST",
            &format!(
                "/api/proposals/{}/approve",
                second["id"].as_str().expect("id")
            ),
            None,
            "session:owner",
        )
        .await;
    assert_eq!(proposals.status, 400, "{}", proposals.body);
    assert_eq!(
        serde_json::from_str::<Value>(&proposals.body).expect("json")["detail"],
        json!("change proposal conflict (file_modified_since_proposal): drifts.md")
    );
    assert_eq!(
        std::fs::read_to_string(workspace.root().join("drifts.md")).expect("read"),
        "drifted\n"
    );
}

#[tokio::test]
async fn the_standalone_json_store_writes_a_document_governance_state_reads() {
    let data = tempfile::tempdir().expect("data dir");
    let agent_root = data.path().join("agent_workspace");
    let workspace = Workspace::new(&agent_root).expect("workspace");
    std::fs::write(workspace.root().join("standalone.md"), "before\n").expect("seed");

    let json_store = JsonProposalStore::new(data.path());
    let Verdict::Proposed { proposal, .. } = (Governor {
        workspace: &workspace,
        store: &json_store,
        user_email: Some("owner@lattice.test"),
        workspace_id: None,
        conversation_id: None,
        formats: None,
    })
    .review(
        "write_file",
        &args(json!({"path": "standalone.md", "content": "after\n"})),
        &write_policy(),
    ) else {
        panic!("must stage");
    };
    let staged_id = proposal["id"].as_str().expect("id").to_string();

    let mut env = std::collections::HashMap::new();
    env.insert(
        "LATTICEAI_DATA_DIR".to_string(),
        data.path().to_string_lossy().into_owned(),
    );
    let mut config = AuthConfig::from_map(&env, None);
    config.data_dir = data.path().to_path_buf();
    let auth = AuthState::with_clock(config, Clock::frozen(1_786_000_000.0));
    let gov = GovernanceState::open(
        Arc::clone(&auth),
        data.path().to_path_buf(),
        agent_root.clone(),
        None,
    );
    let platform_item = ProposalStore::create(
        &gov,
        &NewReviewItem {
            title: "파일 수정 제안: other.md".into(),
            summary: "s".into(),
            source: "change_proposal".into(),
            kind: "file_update".into(),
            payload: json!({"path": "other.md"}),
            provenance: json!({"proposed_by": "agent"}),
            user_email: Some("owner@lattice.test".into()),
            workspace_id: None,
        },
    )
    .expect("platform create");

    let document: Value = serde_json::from_str(
        &std::fs::read_to_string(data.path().join("workspace_os.json")).expect("read"),
    )
    .expect("json");
    let rows = document["review_items"].as_array().expect("rows");
    assert_eq!(
        rows.len(),
        2,
        "the platform's save must not drop the standalone item"
    );
    let ids: Vec<&str> = rows
        .iter()
        .map(|row| row["id"].as_str().unwrap_or_default())
        .collect();
    assert!(ids.contains(&staged_id.as_str()), "{ids:?}");
    assert!(
        ids.contains(&platform_item["id"].as_str().expect("id")),
        "{ids:?}"
    );
    let keys = |value: &Value| {
        let mut names: Vec<String> = value.as_object().expect("object").keys().cloned().collect();
        names.sort();
        names
    };
    assert_eq!(keys(&rows[0]), keys(&rows[1]));
    assert_eq!(rows[0]["status"], json!("pending"));
    assert_eq!(rows[0]["workspace_id"], json!("personal"));
    for key in ["version", "identity", "active_workspace", "workspaces"] {
        assert!(document.get(key).is_some(), "missing {key}");
    }
}

#[tokio::test]
async fn a_spoken_approval_applies_a_text_change_and_leaves_the_rest_for_a_press() {
    let install = Install::start().await;
    let workspace = Workspace::new(&install.agent_root).expect("workspace");
    let mut staged = Vec::new();
    for (name, risk) in [("spoken.md", "write"), ("pressed.md", "exec")] {
        std::fs::write(workspace.root().join(name), "before\n").expect("seed");
        let verdict = Governor {
            workspace: &workspace,
            store: &install.gov,
            user_email: Some("owner@lattice.test"),
            workspace_id: Some("personal"),
            conversation_id: None,
            formats: None,
        }
        .review(
            "write_file",
            &args(json!({"path": name, "content": "after\n"})),
            &ToolPolicy {
                risk: risk.into(),
                ..write_policy()
            },
        );
        let Verdict::Proposed { proposal, .. } = verdict else {
            panic!("an overwrite under strict must stage: {verdict:?}");
        };
        staged.push(proposal["id"].as_str().expect("id").to_string());
    }
    let draft = install
        .issue(
            "POST",
            "/automation/reviews",
            Some(&json!({"title": "Every morning", "source": "workflow_run",
                         "kind": "automation_draft"})),
            "session:owner",
        )
        .await;
    let draft: Value = serde_json::from_str(&draft.body).expect("json");
    staged.push(draft["id"].as_str().expect("id").to_string());

    for (item, status) in staged.iter().zip([200, 409, 409]) {
        let path = format!("/automation/reviews/{item}/approve?by_voice=true");
        let answer = install.issue("POST", &path, None, "session:owner").await;
        assert_eq!(answer.status, status, "{}", answer.body);
        if status == 409 {
            let body: Value = serde_json::from_str(&answer.body).expect("json");
            assert_eq!(body["detail"]["error"], json!("needs_press"));
        }
    }
    let text = |name: &str| std::fs::read_to_string(workspace.root().join(name)).expect("read");
    assert_eq!(text("spoken.md"), "after\n");
    assert_eq!(text("pressed.md"), "before\n");
}

#[test]
fn a_legacy_clipped_hash_cannot_authorize_replacement() {
    use lattice_platform_agent::governance::change_proposals::{
        apply_staged_change, ProposalConflict,
    };
    let dir = tempfile::tempdir().unwrap();
    let workspace = Workspace::new(dir.path().join("work")).unwrap();
    let prefix = "a".repeat(lattice_auth::governance::proposals::MAX_STAGED_BYTES);
    let path = workspace.root().join("memo.txt");
    let all = format!("{prefix}tail");
    std::fs::write(&path, &all).unwrap();
    let payload = json!({"new_content":"replacement", "base_exists":true, "base_sha256":lattice_base::runtime::sha256_text(&prefix)});
    assert!(matches!(
        apply_staged_change(&workspace, &payload, "memo.txt", "file_update"),
        Err(ProposalConflict::Conflict(_))
    ));
    assert_eq!(std::fs::read_to_string(path).unwrap(), all);
}
