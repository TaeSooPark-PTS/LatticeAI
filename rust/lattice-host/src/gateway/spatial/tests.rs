use super::*;
use axum::{
    body::{to_bytes, Body},
    http::Request,
};
use lattice_auth::{AuthConfig, AuthState};
use lattice_base::store::RuntimeConfig;
use tower::ServiceExt;

fn setup() -> (tempfile::TempDir, Router, GraphWriter) {
    let root = tempfile::tempdir().unwrap();
    let config = RuntimeConfig::resolve(root.path().to_str(), None, None, None);
    let store = Arc::new(config.open_store().unwrap());
    let writer = GraphWriter::open(store.clone(), root.path().join("blobs")).unwrap();
    let api = Arc::new(
        RetrievalApiState::new(AuthState::new(AuthConfig::default()), Some(store), config)
            .with_graph(writer.clone()),
    );
    let app = router(api.clone()).merge(lattice_retrieval::knowledge_graph_api::router(api));
    (root, app, writer)
}

async fn send(
    app: &Router,
    method: &str,
    path: &str,
    workspace: &str,
    body: Value,
    code: Code,
) -> Value {
    let req = Request::builder()
        .uri(path)
        .method(method)
        .header("content-type", "application/json")
        .header("x-workspace-id", workspace)
        .header("x-lattice-idempotency-key", "test")
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
    assert_eq!(status, code, "{path} {}", String::from_utf8_lossy(&bytes));
    if bytes.starts_with(b"glTF") {
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert!(headers["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment"));
        return json!(sha256_bytes(&bytes));
    }
    if bytes.starts_with(b"event:") {
        return json!(String::from_utf8_lossy(&bytes));
    }
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn spatial_roundtrip() {
    let (root, app, writer) = setup();
    writer.store().with_write_txn(|t|{
 t.execute_batch("INSERT INTO nodes_v2(id,label,type,workspace_id,created_at,updated_at) VALUES ('a','A','Document','one','a','a'),('b','B','Document','one','a','a'),('c','C','Document','one','a','a'),('d','D','Document','two','a','a');
 UPDATE nodes_v2 SET superseded_by='a' WHERE id='b';")?;
 Ok(())}).unwrap();
    let graph = "/knowledge-graph/graph?dim=3d&layout=precomputed&limit=2";
    let view = send(&app, "GET", graph, "one", Value::Null, Code::OK).await;
    assert_eq!(view["truncated"], true);
    assert_eq!(view["nodes"][1]["superseded"], true);
    for n in view["nodes"].as_array().unwrap() {
        let i = n["community_index"].as_u64().unwrap() as usize;
        assert_eq!(
            view["community_hulls"][i]["community_id"],
            n["community_id"]
        );
        assert_eq!(view["community_hulls"][i]["community_index"], i);
    }
    let url = "/api/spatial/exports";
    let body = json!({"snapshot_id":view["snapshot_id"],"limit":2,"format":"glb"});
    send(&app, "POST", url, "two", body.clone(), Code::CONFLICT).await;
    let first = send(&app, "POST", url, "one", body.clone(), Code::CREATED).await;
    assert_eq!(first["node_count"], 1);
    assert!(first.get("approval_token_hash").is_none());
    assert_eq!(
        first,
        send(&app, "POST", url, "one", body, Code::CREATED).await
    );
    let path = first["download_url"].as_str().unwrap();
    send(&app, "GET", path, "two", Value::Null, Code::NOT_FOUND).await;
    assert_eq!(
        send(&app, "GET", path, "one", Value::Null, Code::OK).await,
        first["sha256"]
    );
    let job = path.trim_end_matches("/download");
    let sse = send(
        &app,
        "GET",
        &format!("{job}/events"),
        "one",
        Value::Null,
        Code::OK,
    )
    .await;
    assert!(sse.as_str().unwrap().starts_with("event: spatial_export\n"));
    let artifact = root
        .path()
        .join("spatial_exports")
        .join(first["job_id"].as_str().unwrap())
        .join("graph.glb");
    assert!(artifact.exists());
    send(&app, "DELETE", job, "one", Value::Null, Code::NO_CONTENT).await;
    assert!(!artifact.exists());
    let same = send(&app, "GET", graph, "one", Value::Null, Code::OK).await;
    assert_eq!(same["snapshot_id"], view["snapshot_id"]);
    writer
        .store()
        .with_write_txn(|t| {
            t.execute("UPDATE nodes_v2 SET label='new' WHERE id='a'", [])?;
            Ok(())
        })
        .unwrap();
    let changed = send(&app, "GET", graph, "one", Value::Null, Code::OK).await;
    assert_ne!(changed["snapshot_id"], view["snapshot_id"]);
}

#[tokio::test]
async fn spatial_bookmark_partition_and_soft_delete() {
    let (_root, app, writer) = setup();
    let base = "/api/spatial/bookmarks";
    let v = send(
        &app,
        "POST",
        base,
        "a",
        json!({"name":"view","camera":{"x":5}}),
        Code::CREATED,
    )
    .await;
    let path = format!("{base}/{}", v["id"].as_str().unwrap());
    send(
        &app,
        "PATCH",
        &path,
        "b",
        json!({"name":"other"}),
        Code::NOT_FOUND,
    )
    .await;
    let patch = send(&app, "PATCH", &path, "a", json!({"name":"saved"}), Code::OK).await;
    assert_eq!(patch["camera"], v["camera"]);
    assert!(writer
        .list_spatial_bookmarks(&Partition {
            owner: "other".into(),
            workspace: "a".into()
        })
        .unwrap()
        .is_empty());
    send(&app, "DELETE", &path, "a", Value::Null, Code::NO_CONTENT).await;
    assert_eq!(
        send(&app, "GET", base, "a", Value::Null, Code::OK).await["bookmarks"],
        json!([])
    );
}

#[tokio::test]
async fn spatial_approval_recovery_and_restore() {
    let (root, app, writer) = setup();
    let partition = Partition {
        owner: String::new(),
        workspace: "one".into(),
    };
    let id = random_id().unwrap();
    let hash = sha256_text("secret");
    let mut record = ExportRecord {
        id: &id,
        format: "blend",
        snapshot_id: "snapshot",
        layout_version: 1,
        request_sha256: "req",
        key: None,
        token_hash: Some(&hash),
        nodes: 0,
        edges: 0,
        engine_version: "5.3.1",
    };
    assert!(writer.record_spatial_export(&partition, &record).unwrap());
    let path = format!("/api/spatial/exports/{id}/approval");
    send(
        &app,
        "POST",
        &path,
        "one",
        json!({"token":"bad"}),
        Code::FORBIDDEN,
    )
    .await;
    let rejected = send(
        &app,
        "POST",
        &path,
        "one",
        json!({"token":"secret","approve":false}),
        Code::OK,
    )
    .await;
    assert_eq!(rejected["status"], "cancelled");
    assert!(!writer
        .transition_spatial_export(&partition, &id, Transition::Approve)
        .unwrap());
    let queued = random_id().unwrap();
    record.id = &queued;
    record.token_hash = None;
    writer.record_spatial_export(&partition, &record).unwrap();
    assert_eq!(writer.reset_interrupted_spatial_exports().unwrap(), 1);
    let missing = random_id().unwrap();
    record.id = &missing;
    writer.record_spatial_export(&partition, &record).unwrap();
    writer
        .transition_spatial_export(&partition, &missing, Transition::Start)
        .unwrap();
    writer
        .transition_spatial_export(
            &partition,
            &missing,
            Transition::Complete {
                path: "absent",
                bytes: 4,
                sha256: "x",
                report: None,
            },
        )
        .unwrap();
    writer
        .store()
        .with_write_conn(|c| GraphWriter::restore_spatial_exports(c, root.path()))
        .unwrap();
    assert_eq!(
        writer
            .get_spatial_export(&partition, &missing)
            .unwrap()
            .unwrap()["status"],
        "expired"
    );
    assert_eq!(writer.list_spatial_exports(&partition).unwrap().len(), 3);
}

#[tokio::test]
async fn spatial_capabilities_and_pin_mismatch() {
    let (_root, app, _writer) = setup();
    let v = send(
        &app,
        "GET",
        "/api/spatial/capabilities",
        "one",
        Value::Null,
        Code::OK,
    )
    .await;
    assert_eq!(v["limits"]["max_artifact_bytes"], LIMIT);
    assert_eq!(v["blender"]["approved"], false);
    send(
        &app,
        "POST",
        "/api/spatial/blender/approval",
        "one",
        json!({"binary_sha256":"incorrect","enabled":true}),
        Code::CONFLICT,
    )
    .await;
}

#[test]
fn benign_kernel_probe_filter_remains_fail_closed() {
    assert!(blender::is_benign_kernel_probe(
        "Blender(2325) deny(1) mach-lookup com.apple.system.opendirectoryd.libinfo"
    ));
    assert!(blender::is_benign_kernel_probe(
        "Blender(2325) deny(1) system-info vfs.disk-space"
    ));
    assert!(blender::is_benign_kernel_probe(
        "Blender(2325) deny(1) iokit-open-user-client AGXDeviceUserClient"
    ));
    assert!(!blender::is_benign_kernel_probe(
        "Blender(2325) deny(1) network-outbound 1.1.1.1:443"
    ));
    assert!(!blender::is_benign_kernel_probe(
        "Blender(2325) deny(1) file-write-create /Users/me/.ssh/authorized_keys"
    ));
    assert!(!blender::is_benign_kernel_probe(
        "Blender(2325) deny(1) process-exec /bin/sh"
    ));
    assert!(!blender::is_benign_kernel_probe(
        "Blender(2325) deny(1) file-read-data /Users/me/.env"
    ));
    assert!(!blender::is_benign_kernel_probe("Operation not permitted"));
    assert!(!blender::is_benign_kernel_probe("wall_time_exceeded"));
}
