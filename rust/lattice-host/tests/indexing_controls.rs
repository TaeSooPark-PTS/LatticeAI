#[path = "common/product_controls.rs"]
mod product_controls;

use axum::http::{Method, StatusCode};
use lattice_host::gateway::product::product_router;
use lattice_ingest::local_files_api::{set_indexing_watch, IndexingError, LocalFilesState};
use lattice_platform_core::workspaceos::workspace::{self, deps::IndexingControlError};
use serde_json::json;
use std::sync::Arc;

use product_controls::{product, request};

#[tokio::test]
async fn indexing_controls_resolve_the_watch_through_its_source_and_owner() {
    let dir = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let owner = "index-owner@lattice.test";
    let (state, tokens) = product(dir.path(), &[owner, "other@lattice.test"]);
    state.store.with_write_txn(|conn| {
        conn.execute(
            "INSERT INTO knowledge_sources(id, root_path, os_type, status, consent_json, created_at, updated_at)
             VALUES('source-id', ?1, 'test', 'ready', ?2, 'now', 'now')",
            rusqlite::params![folder.path().to_str(), json!({"owner": owner, "workspace_id": "personal"}).to_string()],
        )?;
        Ok(())
    }).unwrap();
    std::fs::write(dir.path().join("folder_watch.json"), json!({"watches":[{
        "id": "watch-id", "path": folder.path(), "kind": "folder", "owner": owner, "enabled": true,
        "workspace_id": "personal",
    }]}).to_string()).unwrap();
    let router = product_router(&state);
    for source in ["watch-id", "missing"] {
        let path = format!("/workspace/indexing/{source}/pause");
        assert_eq!(
            request(&router, Method::POST, &path, &tokens[0], None, json!({}))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
    let pause = "/workspace/indexing/source-id/pause";
    assert_eq!(
        request(&router, Method::POST, pause, &tokens[1], None, json!({}))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &router,
            Method::POST,
            pause,
            &tokens[0],
            Some("missing"),
            json!({})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    for _ in 0..2 {
        let (status, _, result) =
            request(&router, Method::POST, pause, &tokens[0], None, json!({})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["source"]["id"], "source-id");
        assert_eq!(result["source"]["watch_enabled"], false);
        assert_eq!(result["watch"]["watching"], false);
    }
    let (_, _, list) = request(
        &router,
        Method::GET,
        "/workspace/indexing",
        &tokens[0],
        None,
        json!({}),
    )
    .await;
    assert_eq!(list["sources"][0]["id"], "source-id");
    assert_eq!(list["sources"][0]["watch_enabled"], false);
    let (status, _, result) = request(
        &router,
        Method::POST,
        "/workspace/indexing/source-id/resume",
        &tokens[0],
        None,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["source"]["watch_enabled"], true);
    let disconnected = Arc::new(LocalFilesState::new(
        state.auth.clone(),
        Some(state.store.clone()),
        state.config.clone(),
    ));
    let mut workspace = state.workspace_state.clone();
    workspace.deps.providers.indexing_control = Some(Arc::new(move |id, user, scope, enabled| {
        set_indexing_watch(&disconnected, id, user, scope, enabled).map_err(|error| match error {
            IndexingError::NotFound => IndexingControlError::NotFound,
            IndexingError::Unavailable => IndexingControlError::Unavailable,
        })
    }));
    let disconnected = workspace::router(workspace);
    assert_eq!(
        request(
            &disconnected,
            Method::POST,
            pause,
            &tokens[0],
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        request(
            &disconnected,
            Method::POST,
            pause,
            &tokens[1],
            None,
            json!({})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}
