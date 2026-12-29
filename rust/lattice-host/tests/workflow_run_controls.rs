#[path = "common/product_controls.rs"]
mod product_controls;

use axum::http::{Method, StatusCode};
use lattice_agent::kernel::workflow::DurableWorkflowStore;
use lattice_auth::stable_user_id;
use lattice_host::gateway::product::product_router;
use lattice_platform::workspace::orgs;
use serde_json::json;

use product_controls::{product, request};

#[tokio::test]
async fn only_the_owner_can_approve_and_workspace_admins_can_inspect_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let owner = "workflow-owner@lattice.test";
    let admin = "workflow-admin@lattice.test";
    let (state, tokens) = product(dir.path(), &[owner, admin, "outsider@lattice.test"]);
    let owner_id = stable_user_id(owner);
    let organization = orgs::create_organization_workspace(
        &state.workspace_state.store,
        "Design",
        Some(&owner_id),
        None,
    )
    .unwrap();
    let workspace = organization["workspace_id"].as_str().unwrap();
    orgs::add_member(
        &state.workspace_state.store,
        workspace,
        &stable_user_id(admin),
        "admin",
        Some(&owner_id),
    )
    .unwrap();
    let router = product_router(&state);
    let (status, _, definition) = request(&router, Method::POST, "/workflows/api/definitions", &tokens[0], Some(workspace), json!({
        "name":"Gated workflow",
        "nodes":[
            {"id":"trigger", "type":"trigger", "config":{"trigger":"manual"}, "next":"gate"},
            {"id":"gate", "type":"output", "config":{"requires_approval":true,"value":"private-output","arguments":{"private-key":"private-value"}}},
        ]
    })).await;
    assert_eq!(status, StatusCode::OK, "{definition}");
    let workflow = definition["workflow"]["id"].as_str().unwrap();
    let run_path = format!("/workflows/api/definitions/{workflow}/run");
    let (status, _, result) = request(
        &router,
        Method::POST,
        &run_path,
        &tokens[0],
        Some(workspace),
        json!({"inputs":{"code":"private-input"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    let id = result["run"]["id"].as_str().unwrap();
    let base = format!("/workflows/api/runs/{id}");
    let owner_token = &tokens[0];
    let admin_token = &tokens[1];
    let outsider_token = &tokens[2];
    let inspect = format!("{base}/inspect");
    let trace = format!("{base}/trace");
    let approve = format!("{base}/steps/gate/approve");
    let retry = format!("{base}/steps/gate/retry");
    let (status, _, view) =
        request(&router, Method::GET, &inspect, admin_token, None, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["durable_id"], id);
    assert_eq!(view["can_cancel"], true);
    assert_eq!(view["steps"][1]["can_approve"], false);
    for path in [&inspect, &trace] {
        assert_eq!(
            request(
                &router,
                Method::GET,
                path,
                outsider_token,
                Some(workspace),
                json!({})
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
    for path in [&approve, &retry] {
        assert_eq!(
            request(&router, Method::POST, path, admin_token, None, json!({}))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(
        request(
            &router,
            Method::POST,
            &format!("{base}/resume"),
            owner_token,
            None,
            json!({"approved":true})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (status, headers, challenge) = request(
        &router,
        Method::POST,
        &approve,
        owner_token,
        None,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let approval = json!({"approval_token": challenge["approval_token"]});
    let (left, right) = tokio::join!(
        request(
            &router,
            Method::POST,
            &approve,
            owner_token,
            None,
            approval.clone()
        ),
        request(&router, Method::POST, &approve, owner_token, None, approval)
    );
    let mut statuses = [left.0.as_u16(), right.0.as_u16()];
    statuses.sort_unstable();
    assert_eq!(statuses, [200, 409]);
    state.store.with_write_txn(|connection| {
        for (id, visibility) in [("brain:private-node", "private"), ("brain:shared-node", "workspace")] {
            connection.execute(
                "INSERT INTO nodes_v2(id, type, label, workspace_id, visibility, owner_id, created_at, updated_at)
                 VALUES (?1, 'Document', ?1, ?2, ?3, ?4, 'now', 'now')",
                rusqlite::params![id, workspace, visibility, owner],
            )?;
        }
        Ok(())
    }).unwrap();
    let saved = DurableWorkflowStore::new(dir.path().join("durable_workflows"));
    let mut checkpoint = saved.read_checkpoint(id).unwrap().unwrap();
    let step = checkpoint.steps.get_mut("gate").unwrap();
    step.spec.consulted_node_ids = vec!["brain:private-node".into(), "brain:shared-node".into()];
    saved.save(&mut checkpoint).unwrap();
    let (_, _, owner_view) =
        request(&router, Method::GET, &inspect, owner_token, None, json!({})).await;
    assert_eq!(
        owner_view["steps"][1]["brain_references"],
        json!(["brain:private-node", "brain:shared-node"])
    );
    let (_, _, exported) =
        request(&router, Method::GET, &trace, admin_token, None, json!({})).await;
    assert_eq!(exported["schema_version"], "lattice.workflow.trace.v2");
    assert_eq!(exported["receipt_count"], 2);
    assert_eq!(
        exported["steps"][1]["brain_references"],
        json!(["brain:shared-node"])
    );
    assert!(!exported.to_string().contains("private-"));
    assert!(!exported
        .to_string()
        .contains(challenge["approval_token"].as_str().unwrap()));
    let (_, _, second) = request(
        &router,
        Method::POST,
        &run_path,
        owner_token,
        Some(workspace),
        json!({}),
    )
    .await;
    let second = second["run"]["id"].as_str().unwrap();
    assert_ne!(id, second);
    let (status, _, cancelled) = request(
        &router,
        Method::POST,
        &format!("/workflows/api/runs/{second}/stop"),
        admin_token,
        None,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cancelled["status"], "cancelled");
    state
        .workspace_state
        .store
        .mutate(|state| {
            state["workflow_runs"].as_array_mut().unwrap().push(json!({
                "id":"workflow-run-legacy", "user_email":owner, "workspace_id":workspace,
                "status":"awaiting_approval", "pause":{"node":"gate"}
            }));
            Ok(())
        })
        .unwrap();
    let legacy = "/workflows/api/runs/workflow-run-legacy";
    assert_eq!(
        request(
            &router,
            Method::GET,
            &format!("{legacy}/inspect"),
            owner_token,
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );
    for operation in ["resume", "steps/gate/approve"] {
        let path = format!("{legacy}/{operation}");
        assert_eq!(
            request(
                &router,
                Method::POST,
                &path,
                owner_token,
                None,
                json!({"approved":true})
            )
            .await
            .0,
            StatusCode::CONFLICT
        );
    }
}

#[tokio::test]
async fn null_owner_legacy_runs_expired_tokens_admin_resume_and_retry_limit_hold_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let owner = "owner@lattice.test";
    let admin = "admin@lattice.test";
    let (state, tokens) = product(dir.path(), &[owner, admin]);
    let owner_id = stable_user_id(owner);
    let org = orgs::create_organization_workspace(
        &state.workspace_state.store,
        "Org",
        Some(&owner_id),
        None,
    )
    .unwrap();
    let workspace = org["workspace_id"].as_str().unwrap();
    orgs::add_member(
        &state.workspace_state.store,
        workspace,
        &stable_user_id(admin),
        "admin",
        Some(&owner_id),
    )
    .unwrap();
    let router = product_router(&state);

    let local_dir = tempfile::tempdir().unwrap();
    let local_root = local_dir.path().join("agent");
    std::fs::create_dir_all(&local_root).unwrap();
    let local_origin = "http://127.0.0.1:1";
    let local_state = lattice_host::gateway::onedoor::OneDoorState::open_with_auth(
        lattice_base::store::RuntimeConfig::resolve(
            local_dir.path().to_str(),
            None,
            Some(local_origin),
            Some(local_dir.path()),
        ),
        local_origin,
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
        &local_root,
        lattice_agent::surface::looproutes::LoopConfig {
            worker_origin: local_origin.into(),
            runs_dir: local_dir.path().join("agent_runs"),
            client: None,
            seam: None,
            proposals: None,
            hooks: None,
            external: None,
            pointer: None,
            formats: None,
            sources: None,
            code: Default::default(),
            completion: None,
            interruptions: Default::default(),
            procedures: None,
            journals: None,
            bench: None,
        },
        lattice_auth::AuthConfig {
            require_auth: false,
            data_dir: local_dir.path().into(),
            ..lattice_auth::AuthConfig::default()
        },
    )
    .unwrap();
    let local_router = product_router(&local_state);
    local_state
        .workspace_state
        .store
        .mutate(|s| {
            s["workflow_runs"].as_array_mut().unwrap().push(json!({
                "id": "workflow-run-null-owner",
                "user_email": null,
                "workspace_id": "personal",
                "status": "ok",
                "timeline": []
            }));
            Ok(())
        })
        .unwrap();
    assert_eq!(
        request(
            &local_router,
            Method::GET,
            "/workflows/api/runs/workflow-run-null-owner/inspect",
            "",
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::OK
    );

    let (_, _, def) = request(
        &router,
        Method::POST,
        "/workflows/api/definitions",
        &tokens[0],
        Some(workspace),
        json!({
            "name": "Controls",
            "nodes": [
                {"id":"start", "type":"trigger", "config":{"trigger":"manual"}, "next":"gate"},
                {"id":"gate", "type":"output", "config":{"requires_approval":true}, "next":"read"},
                {"id":"read", "type":"tool", "config":{"tool":"read_file", "args":{"path":"missing.md"}, "max_retries":0}}
            ]
        }),
    )
    .await;
    let wf_id = def["workflow"]["id"].as_str().unwrap();
    let (_, _, started) = request(
        &router,
        Method::POST,
        &format!("/workflows/api/definitions/{wf_id}/run"),
        &tokens[0],
        Some(workspace),
        json!({}),
    )
    .await;
    let run_id = started["run"]["id"].as_str().unwrap();

    assert_eq!(
        request(
            &router,
            Method::POST,
            &format!("/workflows/api/runs/{run_id}/resume"),
            &tokens[1],
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    let (_, _, challenge) = request(
        &router,
        Method::POST,
        &format!("/workflows/api/runs/{run_id}/steps/gate/approve"),
        &tokens[0],
        None,
        json!({}),
    )
    .await;
    let saved = DurableWorkflowStore::new(dir.path().join("durable_workflows"));
    let rec = saved.read_checkpoint(run_id).unwrap().unwrap();
    let mut raw = serde_json::to_value(&rec).unwrap();
    raw["pending_approval"]["expires_at"] = json!(1.0);
    let mut rec = serde_json::from_value(raw).unwrap();
    saved.save(&mut rec).unwrap();
    assert_eq!(
        request(
            &router,
            Method::POST,
            &format!("/workflows/api/runs/{run_id}/steps/gate/approve"),
            &tokens[0],
            None,
            json!({"approval_token": challenge["approval_token"]})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );

    let (_, _, fresh) = request(
        &router,
        Method::POST,
        &format!("/workflows/api/runs/{run_id}/steps/gate/approve"),
        &tokens[0],
        None,
        json!({}),
    )
    .await;
    let (status, _, _) = request(
        &router,
        Method::POST,
        &format!("/workflows/api/runs/{run_id}/steps/gate/approve"),
        &tokens[0],
        None,
        json!({"approval_token": fresh["approval_token"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, owner_trace) = request(
        &router,
        Method::GET,
        &format!("/workflows/api/runs/{run_id}/trace"),
        &tokens[0],
        None,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(owner_trace["schema_version"], "lattice.workflow.trace.v2");

    for n in 0..4 {
        let (st, _, _) = request(
            &router,
            Method::POST,
            &format!("/workflows/api/runs/{run_id}/steps/read/retry"),
            &tokens[0],
            None,
            json!({}),
        )
        .await;
        if n < 3 {
            assert_eq!(st, StatusCode::OK);
        } else {
            assert_eq!(st, StatusCode::CONFLICT);
        }
    }
}
