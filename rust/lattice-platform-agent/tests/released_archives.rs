//! Backups that a released version wrote, opened by this one through the routes.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_auth::{AuthConfig, AuthState, Clock};
use lattice_base::store::{open_read_only, RuntimeConfig, Store};
use lattice_graph_store::graph_write::schema::KG_DB_FORMAT_VERSION;
use lattice_graph_store::graph_write::GraphWriter;
use lattice_platform::portability::{self, PortabilityState};
use lattice_store_api::graph::NodeSpec;
use rusqlite::types::Value as Cell;
use serde_json::{json, Value};

const PASSPHRASE: &str = "fixture password";
const BACKUP: &str = "/api/knowledge-graph/backup";
const RESTORE_BACKUP: &str = "/api/knowledge-graph/restore";
const ARCHIVE: &str = "/api/knowledge-graph/archive";
const VERIFY: &str = "/api/knowledge-graph/archive/verify";
const RESTORE: &str = "/api/knowledge-graph/archive/restore";
/// Tables that a build rebuilds from the others, or that say which build wrote the file.
const DERIVED: [&str; 3] = ["node_fts", "kg_meta", "graph_meta"];

type Rows = Vec<BTreeMap<String, String>>;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(name)
}

fn tables(path: &Path) -> BTreeMap<String, Rows> {
    let conn = open_read_only(path).unwrap();
    let names: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    names
        .into_iter()
        .filter(|name| !DERIVED.iter().any(|derived| name.starts_with(derived)))
        .map(|name| {
            let mut statement = conn.prepare(&format!("SELECT * FROM \"{name}\"")).unwrap();
            let columns: Vec<String> = statement.column_names().map(String::from).collect();
            let rows = statement
                .query_map([], |row| {
                    columns
                        .iter()
                        .map(|column| {
                            let cell: Cell = row.get(column.as_str())?;
                            Ok((column.clone(), format!("{cell:?}")))
                        })
                        .collect()
                })
                .unwrap()
                .collect::<Result<Rows, _>>()
                .unwrap();
            (name, rows)
        })
        .collect()
}

/// Every row of `old` with every one of its columns must stand in `new`.
fn assert_kept(old: &BTreeMap<String, Rows>, new: &BTreeMap<String, Rows>) {
    assert!(old.values().map(Vec::len).sum::<usize>() > 200);
    for (table, rows) in old {
        let now = new
            .get(table)
            .unwrap_or_else(|| panic!("the table {table} is gone"));
        for row in rows {
            let kept = now.iter().any(|candidate| {
                row.iter()
                    .all(|(column, cell)| candidate.get(column) == Some(cell))
            });
            assert!(kept, "{table} lost or changed {row:?}");
        }
    }
}

struct Install {
    folder: tempfile::TempDir,
    graph: GraphWriter,
    origin: String,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Install {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Install {
    async fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let config = RuntimeConfig::resolve(folder.path().to_str(), None, None, None);
        let store = Arc::new(Store::open(&config.graph_db_path()).unwrap());
        let blobs = folder.path().join("knowledge_graph_blobs");
        let graph = GraphWriter::open(store, &blobs).unwrap();
        let mut auth = AuthConfig::from_map(&Default::default(), None);
        auth.data_dir = folder.path().to_path_buf();
        auth.require_auth = false;
        let mut state = PortabilityState::new(AuthState::with_clock(auth, Clock::system()), config);
        state.graph = Some(graph.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = portability::router(state);
        let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self {
            folder,
            graph,
            origin,
            server,
        }
    }

    fn database(&self) -> PathBuf {
        self.folder.path().join("knowledge_graph.sqlite")
    }

    fn format(&self) -> i64 {
        open_read_only(&self.database())
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap()
    }

    fn write(&self, id: &str) {
        self.graph
            .upsert_nodes(&[NodeSpec {
                id: id.into(),
                node_type: "Concept".into(),
                title: id.into(),
                ..NodeSpec::default()
            }])
            .unwrap();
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

    async fn restore(&self, archive: &Path) -> (u16, Value) {
        let body = json!({"path": archive, "passphrase": PASSPHRASE, "confirm": true});
        self.call(RESTORE, body).await
    }
}

fn detail(answer: &Value) -> &str {
    answer["detail"].as_str().unwrap_or_default()
}

/// The archive with one of its outer files changed.
fn altered(archive: &Path, entry: &str, change: impl Fn(&mut Value), into: &Path) {
    let mut source = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    let mut target = zip::ZipWriter::new(std::fs::File::create(into).unwrap());
    for index in 0..source.len() {
        let mut file = source.by_index(index).unwrap();
        let name = file.name().unwrap().to_string();
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        if name == entry {
            let mut value: Value = serde_json::from_slice(&bytes).unwrap();
            change(&mut value);
            bytes = value.to_string().into_bytes();
        }
        target
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        target.write_all(&bytes).unwrap();
    }
    target.finish().unwrap();
}

#[tokio::test]
async fn a_backup_of_16_0_0_restores_without_losing_a_row() {
    let archive = fixture("compat/brain-16.0.0.latticebrain");
    let original = tables(&fixture("parity_store.sqlite"));
    let install = Install::start().await;
    install.write("written-before-the-restore");

    let body = json!({"path": archive, "passphrase": PASSPHRASE});
    let (status, answer) = install.call(VERIFY, body).await;
    assert_eq!(status, 200, "{answer}");
    let (status, answer) = install.restore(&archive).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["manifest"]["db_format_version"], json!(4));
    assert_kept(&original, &tables(&install.database()));
    let attachment = install
        .folder
        .path()
        .join("knowledge_graph_blobs/ab/kept.bin");
    assert_eq!(
        std::fs::read(attachment).unwrap(),
        b"an attachment of 16.0.0"
    );

    install.write("written-after-the-restore");
    assert_eq!(install.format(), KG_DB_FORMAT_VERSION);
    let upgraded = tables(&install.database());
    assert_kept(&original, &upgraded);
    let titles: Vec<&String> = upgraded["nodes"].iter().map(|row| &row["title"]).collect();
    let has = |title: &str| titles.iter().any(|cell| cell.contains(title));
    assert!(has("written-after-the-restore") && !has("written-before-the-restore"));

    let (status, again) = install
        .call(ARCHIVE, json!({"passphrase": PASSPHRASE}))
        .await;
    assert_eq!(status, 200, "{again}");
    let other = Install::start().await;
    let path = PathBuf::from(again["path"].as_str().unwrap());
    let (status, answer) = other.restore(&path).await;
    assert_eq!(status, 200, "{answer}");
    assert_kept(&original, &tables(&other.database()));
}

#[tokio::test]
async fn a_backup_of_a_newer_graph_changes_nothing_and_says_what_to_do() {
    let install = Install::start().await;
    install.write("mine");
    let newer = Install::start().await;
    newer.write("theirs");
    let conn = rusqlite::Connection::open(newer.database()).unwrap();
    conn.execute_batch(&format!("PRAGMA user_version={}", KG_DB_FORMAT_VERSION + 1))
        .unwrap();
    drop(conn);
    let before = tables(&install.database());

    let (status, made) = newer.call(ARCHIVE, json!({"passphrase": PASSPHRASE})).await;
    assert_eq!(status, 200, "{made}");
    let archive = PathBuf::from(made["path"].as_str().unwrap());
    let (status, answer) = install.restore(&archive).await;
    assert_eq!(status, 400, "{answer}");
    assert!(detail(&answer).contains("Update Lattice AI"), "{answer}");

    let (status, made) = newer.call(BACKUP, json!({})).await;
    assert_eq!(status, 200, "{made}");
    let (status, answer) = install
        .call(
            RESTORE_BACKUP,
            json!({"path": made["path"], "confirm": true}),
        )
        .await;
    assert_eq!(status, 400, "{answer}");
    assert!(detail(&answer).contains("Update Lattice AI"), "{answer}");

    assert_eq!(tables(&install.database()), before);
    install.write("still-writable");
}

#[tokio::test]
async fn an_archive_of_a_later_major_format_is_named_as_newer() {
    let install = Install::start().await;
    let later = install.folder.path().join("later.latticebrain");
    let archive = fixture("compat/brain-16.0.0.latticebrain");
    let version = |major: u64| move |header: &mut Value| header["format_version"] = json!(major);
    altered(&archive, "header.json", version(2), &later);
    let (status, answer) = install.restore(&later).await;
    assert_eq!(status, 400, "{answer}");
    assert_eq!(
        detail(&answer),
        ".latticebrain format 2.0 is newer than this build understands (1.0); update Lattice AI"
    );
}

/// Every table, index, view and trigger of a graph, one statement each, in order of name.
fn schema(path: &Path) -> String {
    let conn = open_read_only(path).unwrap();
    let statements: Vec<String> = conn
        .prepare("SELECT sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY type, name")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|sql| {
            sql.unwrap()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                + ";\n"
        })
        .collect();
    statements.concat()
}

#[tokio::test]
async fn format_5_is_what_16_1_0_released() {
    let frozen = std::fs::read_to_string(fixture("compat/graph-format-5.sql")).unwrap();
    let install = Install::start().await;
    install.write("first");
    assert_eq!(install.format(), 5);
    assert_eq!(
        schema(&install.database()),
        frozen,
        "a released format is not edited: raise KG_DB_FORMAT_VERSION and add a new file"
    );
}

#[tokio::test]
async fn a_backup_of_16_1_0_restores_without_losing_a_row() {
    let archive = fixture("compat/brain-16.1.0.latticebrain");
    let original = tables(&fixture("parity_store.sqlite"));
    let install = Install::start().await;
    install.write("written-before-the-restore");

    let (status, answer) = install.restore(&archive).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["manifest"]["db_format_version"], json!(5));
    let restored = tables(&install.database());
    assert_kept(&original, &restored);
    assert_eq!(
        std::fs::read(
            install
                .folder
                .path()
                .join("knowledge_graph_blobs/ab/kept.bin")
        )
        .unwrap(),
        b"an attachment of 16.0.0"
    );
    let titled = |rows: &BTreeMap<String, Rows>, title: &str| {
        rows["nodes"].iter().any(|row| row["title"].contains(title))
    };
    assert!(titled(&restored, "written-by-16.1.0"));
    assert!(!titled(&restored, "written-before-the-restore"));

    install.write("written-after-the-restore");
    let after = tables(&install.database());
    assert_kept(&original, &after);
    assert!(titled(&after, "written-by-16.1.0") && titled(&after, "written-after-the-restore"));
}

#[tokio::test]
#[ignore = "writes the files of the release that is being made"]
async fn write_the_files_of_this_release() {
    let into = PathBuf::from(std::env::var("LATTICE_FROZEN_INTO").unwrap());
    let install = Install::start().await;
    install.write("first");
    std::fs::write(
        into.join(format!("graph-format-{KG_DB_FORMAT_VERSION}.sql")),
        schema(&install.database()),
    )
    .unwrap();
    let source = fixture("compat/brain-16.0.0.latticebrain");
    let (status, answer) = install.restore(&source).await;
    assert_eq!(status, 200, "{answer}");
    let version = env!("CARGO_PKG_VERSION");
    install.write(&format!("written-by-{version}"));
    let (status, made) = install
        .call(ARCHIVE, json!({"passphrase": PASSPHRASE}))
        .await;
    assert_eq!(status, 200, "{made}");
    let target = into.join(format!("brain-{version}.latticebrain"));
    assert!(!target.exists(), "a frozen file is never written again");
    std::fs::copy(made["path"].as_str().unwrap(), target).unwrap();
}
