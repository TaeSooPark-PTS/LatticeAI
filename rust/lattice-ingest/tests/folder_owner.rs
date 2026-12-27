use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_ingest::local_files_api::{self, LocalApprovals, LocalFilesState};
use serde_json::{json, Value};

struct Install {
    origin: String,
    permissions: Arc<LocalApprovals>,
    db: PathBuf,
    _handle: tokio::task::JoinHandle<()>,
}

impl Install {
    async fn start(data: &Path) -> Self {
        let folder = data.join("notes");
        std::fs::create_dir_all(&folder).expect("folder");
        std::fs::write(
            folder.join("standup.md"),
            "ship the backup snapshot today\n",
        )
        .expect("note");

        let mut env = HashMap::new();
        env.insert(
            "LATTICEAI_DATA_DIR".into(),
            data.to_string_lossy().into_owned(),
        );
        env.insert("LATTICEAI_HOST".into(), "127.0.0.1".into());
        env.insert("LATTICEAI_PORT".into(), "4825".into());
        let mut config = AuthConfig::from_map(&env, None);
        config.data_dir = data.to_path_buf();
        assert!(
            !config.require_auth && !config.externally_reachable,
            "this install must be trusted_local_owner"
        );
        let auth = AuthState::with_clock(config, Clock::frozen(1_786_000_000.0));

        let runtime = RuntimeConfig::resolve(Some(&data.to_string_lossy()), None, None, Some(data));
        let db = runtime.graph_db_path();
        let store = Arc::new(Store::open(&db).expect("store"));
        let graph = GraphWriter::open(Arc::clone(&store), data.join("knowledge_graph_blobs"))
            .expect("graph");
        let permissions = LocalApprovals::new();
        let state = LocalFilesState::new(auth, Some(store), runtime)
            .with_graph(graph)
            .with_permissions(Arc::clone(&permissions));
        let app = local_files_api::router(Arc::new(state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr: SocketAddr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app.into_make_service()).await;
        });
        Self {
            origin: format!("http://{addr}"),
            permissions,
            db,
            _handle: handle,
        }
    }

    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let client = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .bypass_proxy()
        .timeout(Duration::from_secs(20))
        .build()
        .expect("client");
        let response = client
            .post(format!("{}{path}", self.origin))
            .header("content-type", "application/json")
            .body(serde_json::to_vec(&body).expect("encode"))
            .send()
            .await
            .expect("request");
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        (
            status,
            serde_json::from_str(&text).unwrap_or_else(|_| json!({"raw": text})),
        )
    }
}

#[tokio::test]
async fn trusted_local_owner_can_ingest_a_folder() {
    let data = tempfile::tempdir().expect("tempdir");
    let install = Install::start(data.path()).await;
    let folder = data.path().join("notes");
    let folder_s = folder.to_string_lossy().to_string();

    let (probe_status, probe) = install
        .post(
            "/api/ingestion/folder",
            json!({"path": folder_s, "approved": false}),
        )
        .await;
    assert_eq!(probe_status, 200, "{probe}");
    assert_eq!(probe["permission_required"], json!(true));
    let token = probe["approval_token"].as_str().expect("token").to_string();
    assert!(
        install.permissions.approve(&token),
        "the probe token must be approvable"
    );

    let (status, body) = install
        .post(
            "/api/ingestion/folder",
            json!({
                "path": folder_s,
                "approved": true,
                "approval_token": token,
                "background": false
            }),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], json!("completed"));
    assert!(body["ingested"].as_u64().unwrap_or(0) >= 1, "{body}");
    assert!(
        body["job_id"]
            .as_str()
            .is_some_and(|id| id.starts_with("bg_ingest_")),
        "{body}"
    );

    let conn = lattice_base::store::open_read_only(&install.db).expect("ro");
    let found: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE summary LIKE ?",
            ["%ship the backup snapshot today%"],
            |row| row.get(0),
        )
        .expect("count");
    assert!(found >= 1, "the ingested note must land in the Brain");
}

async fn approved_folder(install: &Install, folder: &str) -> Value {
    let (_, probe) = install
        .post(
            "/api/ingestion/folder",
            json!({"path": folder, "approved": false}),
        )
        .await;
    let token = probe["approval_token"].as_str().expect("token").to_string();
    assert!(install.permissions.approve(&token));
    let (status, body) = install
        .post(
            "/api/ingestion/folder",
            json!({"path": folder, "approved": true, "approval_token": token, "background": false}),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    body
}

#[tokio::test]
async fn interrupted_folder_jobs_resume_from_their_page_cursor() {
    let data = tempfile::tempdir().expect("tempdir");
    let install = Install::start(data.path()).await;
    let folder = data.path().join("notes");
    for (name, text) in [
        ("a.md", "alpha note"),
        ("b.md", "bravo note"),
        ("c.md", "charlie note"),
    ] {
        std::fs::write(folder.join(name), text).expect("note");
    }
    let folder_s = folder.to_string_lossy().to_string();
    let body = approved_folder(&install, &folder_s).await;
    let job_id = body["job_id"].as_str().expect("job").to_string();
    let resume = format!("/api/ingestion/jobs/{job_id}/resume");
    let (status, done) = install.post(&resume, json!({})).await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(done["status"], "nothing_to_resume");

    std::fs::write(folder.join("d.md"), "delta note written after the crash").expect("note");
    {
        let conn = rusqlite::Connection::open(&install.db).expect("rw");
        conn.execute(
            "UPDATE ingestion_jobs SET status = 'running', cursor = 1, cursor_path = 'a.md',
             processed = 1 WHERE job_id = ?1",
            [&job_id],
        )
        .expect("interrupt");
        conn.execute(
            "INSERT INTO ingestion_jobs(job_id, status, total, processed, failed, errors_json,
             created_at, updated_at, items_json, done_indices_json)
             VALUES ('legacy', 'partial', 3, 1, 0, '[]', 't', 't', '{}', '[]')",
            [],
        )
        .expect("legacy");
    }
    let (status, resumed) = install.post(&resume, json!({})).await;
    assert_eq!(status, 200, "{resumed}");
    assert_eq!(resumed["status"], "resumed", "{resumed}");
    assert_eq!(resumed["resumed_from"], 1);
    assert_eq!(resumed["remaining"], 4);
    let mut finished = Value::Null;
    for _ in 0..100 {
        let conn = lattice_base::store::open_read_only(&install.db).expect("ro");
        let state: String = conn
            .query_row(
                "SELECT status FROM ingestion_jobs WHERE job_id = ?1",
                [&job_id],
                |row| row.get(0),
            )
            .expect("status");
        if state != "running" {
            finished = json!(state);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(finished, json!("completed"));
    let conn = lattice_base::store::open_read_only(&install.db).expect("ro");
    let delta: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM nodes WHERE summary LIKE '%delta note%'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert!(delta >= 1);
    let (status, legacy) = install
        .post("/api/ingestion/jobs/legacy/resume", json!({}))
        .await;
    assert_eq!(status, 200, "{legacy}");
    assert_eq!(legacy["status"], "not_resumable");
}

#[tokio::test]
async fn concurrent_folders_get_distinct_durable_job_numbers() {
    let data = tempfile::tempdir().unwrap();
    let install = Arc::new(Install::start(data.path()).await);
    let folder = data.path().join("notes").display().to_string();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let install = Arc::clone(&install);
        let folder = folder.clone();
        tasks.spawn(async move {
            approved_folder(&install, &folder).await["job_id"]
                .as_str()
                .unwrap()
                .to_owned()
        });
    }
    let ids: std::collections::BTreeSet<_> = tasks.join_all().await.into_iter().collect();
    assert_eq!(ids.len(), 12);
    let conn = rusqlite::Connection::open(&install.db).unwrap();
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM ingestion_jobs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        12
    );
    conn.execute(
        "DELETE FROM ingestion_jobs WHERE job_id='bg_ingest_0004'",
        [],
    )
    .unwrap();
    assert_eq!(
        approved_folder(&install, &folder).await["job_id"],
        "bg_ingest_0013"
    );
}

#[tokio::test]
async fn retry_middle_file_after_a_real_partial_job() {
    let data = tempfile::tempdir().unwrap();
    let install = Install::start(data.path()).await;
    let folder = data.path().join("notes");
    for i in 0..36 {
        let content = if i == 7 {
            "   ".to_string()
        } else {
            format!("note {i}")
        };
        std::fs::write(folder.join(format!("{i:02}.md")), content).unwrap();
    }
    let body = approved_folder(&install, folder.to_str().unwrap()).await;
    assert_eq!(body["failed"], 1, "{body}");
    let id = body["job_id"].as_str().unwrap();
    std::fs::write(folder.join("07.md"), "corrected seven").unwrap();
    let (_, reply) = install
        .post(&format!("/api/ingestion/jobs/{id}/resume"), json!({}))
        .await;
    assert!(
        reply["resumed_from"].as_u64().is_some_and(|v| v <= 7),
        "{reply}"
    );
    for _ in 0..100 {
        let conn = lattice_base::store::open_read_only(&install.db).unwrap();
        let (status, total, processed): (String, i64, i64) = conn
            .query_row(
                "SELECT status,total,processed FROM ingestion_jobs WHERE job_id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        if status == "completed" {
            assert_eq!(processed, total);
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not resume");
}
