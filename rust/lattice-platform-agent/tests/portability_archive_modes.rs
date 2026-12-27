use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_base::store::{RuntimeConfig, Store};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_platform::portability::{self, PortabilityState};
use serde_json::{json, Value};

const ARCHIVE: &str = "/api/knowledge-graph/archive";
const IMPORT: &str = "/api/knowledge-graph/archive/import";
const RESTORE: &str = "/api/knowledge-graph/archive/restore";

struct Node {
    dir: tempfile::TempDir,
    store: Arc<Store>,
    origin: String,
    server: tokio::task::JoinHandle<()>,
    restored: Arc<Mutex<Vec<PathBuf>>>,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Node {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        std::fs::create_dir(path.join("approved")).unwrap();
        let config = RuntimeConfig::resolve(path.to_str(), None, None, None)
            .with_archive_export_roots(vec![path.join("approved")]);
        let store = Arc::new(Store::open(&config.graph_db_path()).unwrap());
        let blobs = path.join("knowledge_graph_blobs");
        let graph = GraphWriter::open(store.clone(), &blobs).unwrap();
        let mut auth = AuthConfig::from_map(&Default::default(), None);
        auth.data_dir = path.to_path_buf();
        auth.require_auth = false;
        let mut state = PortabilityState::new(AuthState::with_clock(auth, Clock::system()), config);
        state.graph = Some(graph);
        let restored = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&restored);
        state.known_index_trigger = Some(lattice_search::bm25::changes::is_change_trigger);
        state.on_database_restored = Some(Arc::new(move |path: &Path| {
            lattice_search::bm25::changes::install_at(path).unwrap();
            seen.lock().unwrap().push(path.to_path_buf());
        }));
        let server = portability::router(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
        Self {
            dir,
            store,
            origin,
            server,
            restored,
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn sql(&self, sql: &str) {
        self.store
            .with_write_conn(|conn| Ok(conn.execute_batch(sql)?))
            .unwrap();
    }

    fn scalar<T: rusqlite::types::FromSql>(&self, sql: &str) -> T {
        self.store
            .with_read_conn(|conn| Ok(conn.query_row(sql, [], |row| row.get(0))?))
            .unwrap()
    }

    async fn call(&self, route: &str, body: Value) -> (u16, Value) {
        let response = lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client")
        .post(format!("{}{route}", self.origin))
        .header("x-lattice-language", "en")
        .json(&body)
        .send()
        .await
        .unwrap();
        let status = response.status().as_u16();
        (status, response.json().await.unwrap())
    }

    async fn make_archive(&self) -> PathBuf {
        let (status, response) = self
            .call(ARCHIVE, json!({"passphrase": "fixture password"}))
            .await;
        assert_eq!(status, 200, "{response}");
        PathBuf::from(response["path"].as_str().unwrap())
    }

    fn blob(&self, name: &str) -> PathBuf {
        self.path().join("knowledge_graph_blobs").join(name)
    }
}

fn archive_body(path: &Path) -> Value {
    json!({"path": path, "passphrase": "fixture password"})
}

#[tokio::test]
async fn replacement_preview_and_apply_require_the_right_mode_and_confirmation() {
    let node = Node::new().await;
    node.sql("INSERT INTO nodes VALUES ('original','Concept','original',NULL,'{}','{}','t','t')");
    let path = node.make_archive().await;
    node.sql("INSERT INTO nodes VALUES ('later','Concept','later',NULL,'{}','{}','t','t')");
    for mode in [
        json!("unknown"),
        json!(false),
        json!(null),
        json!(["merge"]),
    ] {
        let mut body = archive_body(&path);
        body["mode"] = mode;
        assert_eq!(node.call(IMPORT, body).await.0, 400);
    }
    assert_eq!(
        node.call(RESTORE, json!({"mode": "merge", "dry_run": true}))
            .await
            .0,
        400
    );
    for (route, mode) in [(IMPORT, Some("replace")), (RESTORE, None)] {
        let mut body = archive_body(&path);
        if let Some(mode) = mode {
            body["mode"] = json!(mode);
        }
        for value in [json!(false), json!("true"), json!(1)] {
            body["confirm"] = value;
            let (status, response) = node.call(route, body.clone()).await;
            assert_eq!(status, 400, "{response}");
            assert!(response["detail"].as_str().unwrap().contains("confirm"));
        }
        body["dry_run"] = json!(true);
        let (status, preview) = node.call(route, body).await;
        assert_eq!(status, 200, "{preview}");
        assert_eq!(preview["mode"], "replace");
        assert_eq!(preview["preview"]["point_in_time"], true);
        assert_eq!(preview["preview"]["current_counts"]["nodes"], 2);
        assert_eq!(preview["preview"]["resulting_counts"]["nodes"], 1);
    }
    assert_eq!(node.scalar::<i64>("SELECT COUNT(*) FROM nodes"), 2);
    assert!(node.restored.lock().unwrap().is_empty());
    let mut body = archive_body(&path);
    body["confirm"] = json!(true);
    let (status, applied) = node.call(RESTORE, body).await;
    assert_eq!(status, 200, "{applied}");
    assert_eq!(node.scalar::<i64>("SELECT COUNT(*) FROM nodes"), 1);
    assert!(Path::new(applied["pre_restore_backup"].as_str().unwrap()).is_file());
    let graph_db = node.path().join("knowledge_graph.sqlite");
    assert_eq!(*node.restored.lock().unwrap(), vec![graph_db]);
}

#[tokio::test]
async fn merge_rechecks_point_in_time_collisions_and_keeps_live_rows_and_bytes() {
    let source = Node::new().await;
    let target = Node::new().await;
    let common = "INSERT INTO nodes VALUES
        ('common','Concept','same',NULL,'{}','{}','t','t'),
        ('bound','Concept','bound',NULL,'{}','{}','t','t')";
    source.sql(common);
    target.sql(common);
    source.sql(
        "INSERT INTO nodes_v2 (id,type,label,owner_id,workspace_id,created_at,updated_at)
        VALUES ('bound','Concept','incoming','alice','workspace-a','t','t');
        INSERT INTO nodes VALUES ('incoming','Concept','incoming',NULL,'{}','{}','t','t');
        INSERT INTO edges VALUES ('edge-binding','bound','incoming','RELATES_TO',1.0,'{}','t');
        INSERT INTO edges VALUES ('edge-safe','common','incoming','RELATES_TO',1.0,'{}','t');",
    );
    target.sql(
        "INSERT INTO nodes_v2 (id,type,label,owner_id,workspace_id,created_at,updated_at)
        VALUES ('bound','Concept','local','bob','workspace-b','t','t')",
    );
    std::fs::create_dir_all(source.blob("").as_path()).unwrap();
    std::fs::create_dir_all(target.blob("").as_path()).unwrap();
    std::fs::write(source.blob("changed.bin"), b"incoming").unwrap();
    std::fs::write(source.blob("new.bin"), b"new").unwrap();
    let path = source.make_archive().await;
    let mut body = archive_body(&path);
    body["dry_run"] = json!(true);
    let (status, preview) = target.call(IMPORT, body).await;
    assert_eq!(status, 200, "{preview}");
    assert_eq!(preview["mode"], "merge");
    assert_eq!(preview["preview"]["point_in_time"], true);
    let predicted = &preview["preview"]["merge"]["tables"];
    assert_eq!(predicted["edges"]["conflicts"], json!(["edge-binding"]));
    assert_eq!(predicted["nodes"]["unchanged"], 1);
    assert_eq!(predicted["blobs"]["additions"], 2);
    assert_eq!(target.scalar::<i64>("SELECT COUNT(*) FROM edges"), 0);

    std::fs::write(target.blob("changed.bin"), b"local").unwrap();
    target.sql("UPDATE nodes SET title='edited after preview' WHERE id='common'");
    let (status, applied) = target.call(IMPORT, archive_body(&path)).await;
    assert_eq!(status, 200, "{applied}");
    assert_eq!(
        applied["merge"]["tables"]["blobs"]["conflicts"],
        json!(["changed.bin"])
    );
    assert_eq!(
        applied["merge"]["tables"]["nodes"]["conflicts"],
        json!(["bound", "common"])
    );
    assert_eq!(target.scalar::<String>("SELECT id FROM edges"), "edge-safe");
    assert_eq!(
        target.scalar::<String>("SELECT label FROM nodes_v2 WHERE id='bound'"),
        "local"
    );
    assert_eq!(
        target.scalar::<String>("SELECT title FROM nodes WHERE id='common'"),
        "edited after preview"
    );
    assert_eq!(std::fs::read(target.blob("changed.bin")).unwrap(), b"local");
    assert_eq!(std::fs::read(target.blob("new.bin")).unwrap(), b"new");
}

#[tokio::test]
async fn approved_export_roots_allow_new_files_and_reject_existing_destinations() {
    let node = Node::new().await;
    let path = node.path().join("approved/output.latticebrain");
    let body = json!({"path": path, "passphrase": "fixture password"});
    assert_eq!(node.call(ARCHIVE, body.clone()).await.0, 200);
    let before = std::fs::read(&path).unwrap();
    assert_eq!(node.call(ARCHIVE, body).await.0, 400);
    assert_eq!(std::fs::read(path).unwrap(), before);
    let outside = node.path().join("outside.latticebrain");
    assert_eq!(
        node.call(
            ARCHIVE,
            json!({"path": outside, "passphrase": "fixture password"})
        )
        .await
        .0,
        400
    );
    assert!(!outside.exists());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(node.path(), node.path().join("approved/link")).unwrap();
        let link = node.path().join("approved/link/outside.latticebrain");
        assert_eq!(
            node.call(
                ARCHIVE,
                json!({"path": link, "passphrase": "fixture password"})
            )
            .await
            .0,
            400
        );
        assert!(!outside.exists());
    }
}

fn sidecar_rows(path: &Path) -> i64 {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.query_row("SELECT COUNT(*) FROM memory_records", [], |row| row.get(0))
        .unwrap()
}

#[tokio::test]
async fn replace_archives_carry_ledgers_and_sidecar_databases() {
    let node = Node::new().await;
    node.sql("INSERT INTO nodes VALUES ('kept','Concept','kept',NULL,'{}','{}','t','t')");
    node.store
        .with_write_conn(|conn| {
            let model = lattice_knowledge::scenario::CostModel {
                id: "A".into(),
                label: "A".into(),
                fixed: lattice_text::numeric::Decimal::from_int(100),
                per_unit: lattice_text::numeric::Decimal::from_int(1),
                currency: "KRW".into(),
                unit: "ea".into(),
                evidence: Vec::new(),
            };
            lattice_graph_store::scenario_store::save_scenario::<
                _,
                lattice_knowledge::scenario::Assumption,
            >(conn, "personal", "me", "Q1", &[model], &[])
            .map(|_| ())
        })
        .unwrap();
    let memory = node.path().join("harness_memory.sqlite");
    {
        let conn = rusqlite::Connection::open(&memory).unwrap();
        conn.execute_batch(
            "CREATE TABLE memory_records (id TEXT PRIMARY KEY);
             INSERT INTO memory_records VALUES ('remembered');",
        )
        .unwrap();
    }
    let (status, archived) = node
        .call(ARCHIVE, json!({"passphrase": "fixture password"}))
        .await;
    assert_eq!(status, 200, "{archived}");
    assert_eq!(archived["manifest"]["ledgers"]["whatif_scenarios"], 1);
    assert!(archived["manifest"]["sidecars"]["sidecars/harness_memory.sqlite"].is_string());
    let path = PathBuf::from(archived["path"].as_str().unwrap());
    {
        let conn = rusqlite::Connection::open(&memory).unwrap();
        conn.execute("INSERT INTO memory_records VALUES ('later')", [])
            .unwrap();
    }
    assert_eq!(sidecar_rows(&memory), 2);
    let mut body = archive_body(&path);
    body["confirm"] = json!(true);
    let (status, applied) = node.call(RESTORE, body).await;
    assert_eq!(status, 200, "{applied}");
    assert_eq!(
        applied["sidecars_restored"],
        json!(["harness_memory.sqlite"])
    );
    assert_eq!(sidecar_rows(&memory), 1);
    let kept: Vec<_> = std::fs::read_dir(node.path().join("sidecar_backups"))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(sidecar_rows(&kept[0].path()), 2);
    assert_eq!(
        node.scalar::<i64>("SELECT COUNT(*) FROM whatif_scenarios"),
        1
    );
}

const JOURNAL: &str =
    "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name LIKE 'bm25!_%' ESCAPE '!'";
const LINEAGE: &str = "SELECT value FROM kg_meta WHERE key='lineage'";

#[tokio::test]
async fn a_live_store_with_the_search_journal_restores_under_a_new_lineage() {
    let node = Node::new().await;
    let graph_db = node.path().join("knowledge_graph.sqlite");
    lattice_search::bm25::changes::install_at(&graph_db).unwrap();
    let installed: i64 = node.scalar(JOURNAL);
    assert!(installed > 0);
    let path = node.make_archive().await;
    let archived: String = node.scalar(LINEAGE);
    let mut body = archive_body(&path);
    body["confirm"] = json!(true);
    let (status, applied) = node.call(RESTORE, body).await;
    assert_eq!(status, 200, "{applied}");
    assert_eq!(node.scalar::<i64>(JOURNAL), installed);
    assert_ne!(node.scalar::<String>(LINEAGE), archived);
}

#[tokio::test]
async fn restoring_an_archive_without_the_search_journal_installs_it() {
    let node = Node::new().await;
    assert_eq!(node.scalar::<i64>(JOURNAL), 0);
    let path = node.make_archive().await;
    let mut body = archive_body(&path);
    body["confirm"] = json!(true);
    assert_eq!(node.call(RESTORE, body).await.0, 200);
    assert!(node.scalar::<i64>(JOURNAL) > 0);
}

#[tokio::test]
async fn a_trusted_trigger_name_with_other_code_is_refused() {
    for name in ["lattice_touch_nodes_ai", "bm25_nodes_INSERT_NEW"] {
        let node = Node::new().await;
        node.sql(&format!(
            "DROP TRIGGER IF EXISTS {name};
             CREATE TRIGGER {name} AFTER INSERT ON nodes BEGIN DELETE FROM nodes; END;"
        ));
        let path = node.make_archive().await;
        let mut body = archive_body(&path);
        body["confirm"] = json!(true);
        let (status, response) = node.call(RESTORE, body).await;
        assert_eq!(status, 400, "{response}");
        let detail = response["detail"].as_str().unwrap();
        assert!(detail.contains(name), "{detail}");
        assert!(node.restored.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_knowledge_base_with_thousands_of_files_is_backed_up_and_comes_back() {
    const FILES: usize = 6_000;
    let node = Node::new().await;
    std::fs::create_dir_all(node.blob("")).unwrap();
    for number in 0..FILES {
        std::fs::write(node.blob(&format!("{number}.md")), number.to_string()).unwrap();
    }
    let path = node.make_archive().await;
    std::fs::remove_file(node.blob("5999.md")).unwrap();
    std::fs::write(node.blob("4097.md"), "changed").unwrap();
    let mut body = archive_body(&path);
    body["confirm"] = json!(true);
    let (status, answer) = node.call(RESTORE, body).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["blobs"], json!(FILES), "{answer}");
    for name in ["0.md", "4097.md", "5999.md"] {
        let kept = std::fs::read_to_string(node.blob(name)).unwrap();
        assert_eq!(format!("{kept}.md"), name);
    }
}

#[tokio::test]
async fn restore_guard_checks_all_sidecars_before_replacing_live_data() {
    let node = Node::new().await;
    let workflow = node
        .path()
        .join(lattice_base::paths::DURABLE_WORKFLOW_DB_FILE_NAME);
    let memory = node.path().join("harness_memory.sqlite");
    for path in [&workflow, &memory] {
        rusqlite::Connection::open(path)
            .unwrap()
            .execute_batch(
                "PRAGMA page_size=4096; CREATE TABLE memory_records(id TEXT);
             INSERT INTO memory_records VALUES ('before')",
            )
            .unwrap();
    }
    let path = node.make_archive().await;
    node.sql("INSERT INTO nodes VALUES ('live','Concept','live',NULL,'{}','{}','t','t')");
    rusqlite::Connection::open(&workflow)
        .unwrap()
        .execute("INSERT INTO memory_records VALUES ('live')", [])
        .unwrap();
    std::fs::rename(&memory, node.path().join("saved.sqlite")).unwrap();
    std::fs::create_dir(&memory).unwrap();
    let mut body = archive_body(&path);
    body["confirm"] = json!(true);
    let (status, response) = node.call(RESTORE, body.clone()).await;
    assert_eq!(status, 400, "{response}");
    assert_eq!(
        node.scalar::<i64>("SELECT COUNT(*) FROM nodes WHERE id='live'"),
        1
    );
    assert_eq!(sidecar_rows(&workflow), 2);
    assert!(node.restored.lock().unwrap().is_empty());

    std::fs::remove_dir(&memory).unwrap();
    let live = rusqlite::Connection::open(&memory).unwrap();
    live.execute_batch(
        "PRAGMA page_size=8192;
         PRAGMA journal_mode=WAL;
         CREATE TABLE memory_records(id TEXT);
         INSERT INTO memory_records VALUES ('live'),('extra');",
    )
    .unwrap();
    std::fs::create_dir_all(node.blob("later").parent().unwrap()).unwrap();
    std::fs::write(node.blob("later"), "current").unwrap();
    let (status, response) = node.call(RESTORE, body).await;
    assert_eq!(status, 400, "{response}");
    assert!(
        response["detail"]
            .as_str()
            .unwrap()
            .contains("Restoring harness_memory.sqlite failed"),
        "{response}"
    );
    assert_eq!(
        node.scalar::<i64>("SELECT COUNT(*) FROM nodes WHERE id='live'"),
        1
    );
    assert_eq!(sidecar_rows(&workflow), 2);
    assert_eq!(sidecar_rows(&memory), 2);
    assert_eq!(
        std::fs::read_to_string(node.blob("later")).unwrap(),
        "current"
    );
    assert!(node.restored.lock().unwrap().is_empty());
}

#[tokio::test]
async fn restore_guard_verifies_a_plain_backup_and_refuses_damaged_data() {
    let node = Node::new().await;
    let (status, backup) = node.call("/api/knowledge-graph/backup", json!({})).await;
    assert_eq!(status, 200, "{backup}");
    let path = PathBuf::from(backup["path"].as_str().unwrap());
    let verify = "/api/knowledge-graph/archive/verify";
    let (status, report) = node.call(verify, json!({"path":path})).await;
    assert_eq!(status, 200, "{report}");
    assert_eq!(report["signature_verified"], false);
    assert_eq!(report["verified"], true);
    assert_eq!(report["integrity_check"], "ok");
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[80] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(node.call(verify, json!({"path":path})).await.0, 400);
}
