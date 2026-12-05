use std::path::Path;
use std::sync::Arc;

use lattice_harness_api::retrieval::{
    CodeGraph, RepoMapRequest, RetrievalChannel, RetrievalQuery, Retriever, SymbolKind,
};
use lattice_harness_api::HarnessError;
use lattice_rag::{GraphSource, HybridRetriever, TreeSitterCodeGraph};

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    std::fs::write(path, text).expect("write");
}

fn seed(root: &Path) {
    write(
        root,
        "src/store.rs",
        "pub struct Store {\n    rows: Vec<u32>,\n}\n\nimpl Store {\n    pub fn load(path: &str) -> Store {\n        let rows = parse_rows(path);\n        Store { rows }\n    }\n}\n\npub fn parse_rows(path: &str) -> Vec<u32> {\n    path.bytes().map(u32::from).collect()\n}\n",
    );
    write(
        root,
        "src/api.rs",
        "pub fn handle(path: &str) -> usize {\n    let store = Store::load(path);\n    count(&store)\n}\n\nfn count(store: &Store) -> usize {\n    parse_rows(\"x\").len()\n}\n",
    );
    write(
        root,
        "src/cli.rs",
        "pub fn main_entry() {\n    handle(\"data\");\n    parse_rows(\"y\");\n}\n",
    );
    write(
        root,
        "tools/report.py",
        "def summarize(rows):\n    return len(rows)\n",
    );
    write(root, "docs/notes.md", "# notes\nfn not_code() {}\n");
    write(root, "config/settings.json", "{\"a\": 1}\n");
    write(root, "app/Main.kt", "fun main() { println(1) }\n");
    write(root, "target/debug/gen.rs", "pub fn generated() {}\n");
    write(root, ".hidden/secret.rs", "pub fn hidden() {}\n");
}

fn map_request(root: &Path, budget: u32) -> RepoMapRequest {
    RepoMapRequest {
        root: root.to_string_lossy().into_owned(),
        focus_files: Vec::new(),
        focus_symbols: Vec::new(),
        token_budget: budget,
    }
}

#[tokio::test]
async fn definitions_callers_and_callees_follow_the_call_graph() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let graph = TreeSitterCodeGraph::new(dir.path());
    let defs = graph.definitions("parse_rows").await.expect("defs");
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].file, "src/store.rs");
    assert_eq!(defs[0].kind, SymbolKind::Function);
    assert_eq!(defs[0].line, 12);
    assert_eq!(
        defs[0].signature,
        "pub fn parse_rows(path: &str) -> Vec<u32>"
    );
    let callers = graph.callers(&defs[0]).await.expect("callers");
    let names: Vec<(&str, &str)> = callers
        .iter()
        .map(|s| (s.file.as_str(), s.name.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("src/api.rs", "count"),
            ("src/cli.rs", "main_entry"),
            ("src/store.rs", "load")
        ]
    );
    let load = graph.definitions("load").await.expect("load");
    assert_eq!(load[0].kind, SymbolKind::Method);
    let handle = graph.definitions("handle").await.expect("handle");
    let callees = graph.callees(&handle[0]).await.expect("callees");
    let names: Vec<&str> = callees.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, vec!["count", "load"]);
    assert!(graph
        .definitions("generated")
        .await
        .expect("skip")
        .is_empty());
    assert!(graph.definitions("hidden").await.expect("skip").is_empty());
    assert!(graph
        .definitions("not_code")
        .await
        .expect("skip")
        .is_empty());
    assert!(graph
        .definitions("main")
        .await
        .expect("kotlin skipped")
        .is_empty());
    assert_eq!(graph.definitions("summarize").await.expect("py").len(), 1);
}

#[tokio::test]
async fn repo_map_ranks_by_references_and_is_byte_identical_across_runs() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let first = TreeSitterCodeGraph::new(dir.path())
        .repo_map(map_request(dir.path(), 0))
        .await
        .expect("map");
    let second = TreeSitterCodeGraph::new(dir.path())
        .repo_map(map_request(dir.path(), 0))
        .await
        .expect("map again");
    assert_eq!(first, second);
    assert_eq!(first.text.as_bytes(), second.text.as_bytes());
    let order: Vec<&str> = first
        .text
        .lines()
        .filter(|line| !line.starts_with(' '))
        .collect();
    assert_eq!(
        order,
        vec![
            "src/store.rs",
            "src/api.rs",
            "src/cli.rs",
            "tools/report.py"
        ]
    );
    assert!(first.text.contains("  pub fn load(path: &str) -> Store\n"));
    assert!(!first.text.contains("collect()"));
    assert_eq!(first.files, 4);
    assert_eq!(first.symbols, 7);
    assert!(!first.truncated);
    assert_eq!(
        first.tokens,
        lattice_base::tokens::estimate_tokens(&first.text) as u32
    );
}

#[tokio::test]
async fn repo_map_respects_budget_and_focus() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let graph = TreeSitterCodeGraph::new(dir.path());
    let small = graph
        .repo_map(map_request(dir.path(), 30))
        .await
        .expect("small");
    assert!(small.truncated);
    assert!(small.tokens <= 30);
    assert!(small.text.starts_with("src/store.rs\n"));
    let mut focused = map_request(dir.path(), 0);
    focused.focus_files = vec!["tools/report.py".into()];
    focused.focus_symbols = vec!["main_entry".into()];
    let map = graph.repo_map(focused).await.expect("focused");
    assert!(map
        .text
        .starts_with("tools/report.py\n  def summarize(rows):\nsrc/cli.rs\n"));
}

#[tokio::test]
async fn reindex_picks_up_changes_and_rejects_escapes() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let graph = TreeSitterCodeGraph::new(dir.path());
    assert_eq!(graph.reindex(Vec::new()).await.expect("initial"), 4);
    write(
        dir.path(),
        "src/extra.rs",
        "pub fn fresh() { parse_rows(\"z\"); }\n",
    );
    std::fs::remove_file(dir.path().join("tools/report.py")).expect("rm");
    let touched = graph
        .reindex(vec![
            "src/extra.rs".into(),
            "tools/report.py".into(),
            "README.md".into(),
        ])
        .await
        .expect("reindex");
    assert_eq!(touched, 2);
    assert_eq!(graph.definitions("fresh").await.expect("fresh").len(), 1);
    assert!(graph
        .definitions("summarize")
        .await
        .expect("gone")
        .is_empty());
    let parse = graph.definitions("parse_rows").await.expect("parse");
    let callers = graph.callers(&parse[0]).await.expect("callers");
    assert!(callers.iter().any(|s| s.name == "fresh"));
    let error = graph
        .reindex(vec!["../outside.rs".into()])
        .await
        .expect_err("escape");
    assert!(matches!(error, HarnessError::InvalidInput { .. }));
}

#[tokio::test]
async fn missing_root_and_unknown_symbols_are_errors() {
    let dir = tempfile::tempdir().expect("tempdir");
    let graph = TreeSitterCodeGraph::new(dir.path().join("absent"));
    let error = graph.definitions("x").await.expect_err("missing root");
    assert!(matches!(error, HarnessError::NotFound { .. }));
    seed(dir.path());
    let graph = TreeSitterCodeGraph::new(dir.path());
    let mut ghost = graph.definitions("handle").await.expect("handle")[0].clone();
    ghost.name = "ghost".into();
    assert!(matches!(
        graph.callers(&ghost).await.expect_err("ghost"),
        HarnessError::NotFound { .. }
    ));
}

#[tokio::test]
async fn symbol_channel_surfaces_definitions_through_the_retriever() {
    let dir = tempfile::tempdir().expect("tempdir");
    seed(dir.path());
    let data = tempfile::tempdir().expect("data");
    let conn = rusqlite::Connection::open(data.path().join(lattice_base::paths::DB_FILE_NAME))
        .expect("db");
    conn.execute_batch(
        "CREATE TABLE nodes (id TEXT PRIMARY KEY, type TEXT NOT NULL, title TEXT NOT NULL, summary TEXT NOT NULL, metadata_json TEXT NOT NULL DEFAULT '{}', created_at TEXT, updated_at TEXT);",
    )
    .expect("schema");
    drop(conn);
    let retriever = HybridRetriever::new(GraphSource::in_data_dir(data.path()))
        .with_code_graph(Arc::new(TreeSitterCodeGraph::new(dir.path())));
    let mut query = RetrievalQuery::hybrid("where is parse_rows defined", 5);
    query.channels = vec![RetrievalChannel::Symbol];
    query.rerank = false;
    let result = retriever.retrieve(query).await.expect("symbols");
    assert!(result.degraded.is_empty(), "{:?}", result.degraded);
    assert_eq!(result.chunks.len(), 1);
    assert_eq!(
        result.chunks[0].chunk_id.as_str(),
        "symbol:src/store.rs:12:parse_rows"
    );
    assert_eq!(
        result.chunks[0].text,
        "pub fn parse_rows(path: &str) -> Vec<u32>"
    );
    assert_eq!(result.chunks[0].source, "src/store.rs:12");
}
