use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::Store;
use lattice_graph_store::graph_write::dump::{digest_dump, dump_store, Blobs};
use lattice_graph_store::graph_write::{FrozenClock, GraphWriter};
use lattice_store_api::graph::{
    CurateNoiseRequest, CurateRequest, EdgeSpec, ImportRequest, IngestContentRequest,
    IngestEventRequest, IngestFileRequest, IngestMessageRequest, IngestionRecord, NodeSpec,
    RebuildRequest,
};
use serde_json::{json, Map, Value};

const WORK_PLACEHOLDER: &str = "{{WORK}}";

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("fixtures")
        .join("graph_write")
}

fn load(name: &str) -> Value {
    let path = fixture_dir().join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|err| panic!("cannot parse {}: {err}", path.display()))
}

fn parse<T: serde::de::DeserializeOwned>(step: u64, op: &str, args: &Value) -> T {
    serde_json::from_value(args.clone())
        .unwrap_or_else(|err| panic!("step {step} ({op}): cannot read args: {err}"))
}

fn optional_ids(args: &Value) -> Option<Vec<String>> {
    match args.get("ids") {
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .map(|item| item.as_str().unwrap_or_default().to_string())
                .collect(),
        ),
        _ => None,
    }
}

#[test]
fn the_rust_write_engine_reproduces_the_python_store_row_for_row() {
    std::env::set_var("LATTICEAI_EMBED_DIM", "1024");
    std::env::remove_var("LATTICEAI_GRAPH_PROMOTION_REVIEW");

    let scenario = load("scenario.json");
    let snapshots = load("snapshots.json");
    let full_dumps = load("final_store.json");
    let manifest = &scenario["manifest"];

    let work = tempfile::tempdir().expect("temp dir");
    let root = work.path().to_path_buf();
    let uploads = root.join("uploads");
    std::fs::create_dir_all(&uploads).expect("uploads dir");
    let substitutions = path_substitutions(&root, &scenario);

    let clock = Arc::new(FrozenClock::new(
        manifest["frozen_now"].as_str().expect("frozen_now"),
        manifest["vector_op_time_sequence"]
            .as_array()
            .expect("vector_op_time_sequence")
            .iter()
            .map(|value| value.as_f64().expect("a float"))
            .collect(),
        manifest["frozen_pid"].as_u64().expect("frozen_pid") as u32,
        manifest["frozen_perf_counter"]
            .as_f64()
            .expect("frozen_perf_counter"),
    ));
    let store =
        Arc::new(Store::open(&root.join("knowledge_graph.sqlite")).expect("open the store"));
    let writer = GraphWriter::with_parts(
        Arc::clone(&store),
        root.join("knowledge_graph_blobs"),
        LocalEmbeddingModel::new(384),
        clock,
    )
    .expect("open the writer");

    let snapshots = snapshots["snapshots"].as_array().expect("snapshots");
    assert_snapshot(&store, &substitutions, &snapshots[0], 0, "bootstrap");

    let mut checkpoints_seen = 0usize;
    let steps = scenario["steps"].as_array().expect("steps");
    assert_eq!(
        steps.len() + 1,
        snapshots.len(),
        "one snapshot per step, plus the bootstrap"
    );
    for (index, step) in steps.iter().enumerate() {
        let number = step["n"].as_u64().expect("step number");
        let op = step["op"].as_str().expect("step op");
        let args = &step["args"];
        let expected = &step["result"];
        let actual = run_step(&writer, &uploads, number, op, args);
        let actual = rewrite_paths(&actual, &substitutions);
        assert_eq!(
            &actual, expected,
            "step {number} ({op}): the return value diverged"
        );
        assert_snapshot(&store, &substitutions, &snapshots[index + 1], number, op);
        for (name, checkpoint) in full_dumps.as_object().expect("full dumps") {
            if checkpoint["after_step"].as_u64() != Some(number) {
                continue;
            }
            let actual = store
                .with_read_conn(|conn| dump_as_v4(conn, Blobs::Hex, &substitutions, number))
                .expect("dump the store");
            assert_eq!(
                &actual, &checkpoint["dump"],
                "the `{name}` full dump (after step {number}) diverged"
            );
            checkpoints_seen += 1;
        }
    }
    assert_eq!(
        checkpoints_seen,
        full_dumps.as_object().expect("full dumps").len(),
        "every recorded full dump must be compared"
    );
}

fn dump_as_v4(
    conn: &rusqlite::Connection,
    blobs: Blobs,
    substitutions: &[(String, String)],
    step: u64,
) -> Result<Value, lattice_base::store::CoreError> {
    let mut dump = dump_store(conn, blobs, substitutions)?;
    assert_eq!(dump["user_version"], json!(5));
    dump["user_version"] = json!(4);
    let stamp = dump["kg_meta"]
        .as_array_mut()
        .and_then(|rows| {
            rows.iter_mut()
                .find(|row| row["key"] == json!("db_format_version"))
        })
        .expect("the format stamp");
    assert_eq!(stamp["value"], json!("5"));
    stamp["value"] = json!("4");
    if (20..32).contains(&step) {
        // WHY: The Python fixture projected step 20 only into nodes until a full vector rebuild in step 24.
        for (table, key, column) in [
            ("nodes_v2", "id", "attrs"),
            ("vector_embeddings", "item_id", "metadata_json"),
        ] {
            let row = dump[table]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|row| row[key] == "webdoc:82a9e25655117922f16b9537")
                .unwrap();
            let mut meta: Value = serde_json::from_str(row[column].as_str().unwrap()).unwrap();
            assert_eq!(meta["local_only"], true);
            assert_eq!(meta["local_only_reason"], "contains a private decision");
            if table == "nodes_v2" || step < 24 {
                let fields = meta.as_object_mut().unwrap();
                fields.remove("local_only");
                fields.remove("local_only_reason");
                row[column] = json!(lattice_graph_store::graph_write::pyaux::json_of(fields));
            }
        }
    }
    Ok(dump)
}

fn assert_snapshot(
    store: &Arc<Store>,
    substitutions: &[(String, String)],
    expected: &Value,
    number: u64,
    op: &str,
) {
    let dump = store
        .with_read_conn(|conn| dump_as_v4(conn, Blobs::Digest, substitutions, number))
        .expect("dump the store");
    let actual = digest_dump(&dump);
    let expected_tables = expected["tables"].as_object().expect("expected tables");
    let actual_tables = actual["tables"].as_object().expect("actual tables");
    for (table, expected_digest) in expected_tables {
        let actual_digest = actual_tables
            .get(table)
            .unwrap_or_else(|| panic!("step {number} ({op}): table {table} missing from the dump"));
        assert_eq!(
            actual_digest, expected_digest,
            "step {number} ({op}): table `{table}` diverged"
        );
    }
    assert_eq!(
        actual["user_version"], expected["user_version"],
        "step {number} ({op}): user_version diverged"
    );
}

fn run_step(writer: &GraphWriter, uploads: &Path, number: u64, op: &str, args: &Value) -> Value {
    match op {
        "ingest_content" => {
            let request: IngestContentRequest = parse(number, op, args);
            writer
                .ingest_content(&request)
                .expect("ingest_content")
                .to_json()
        }
        "ingest_file" => {
            let filename = args["filename"].as_str().expect("filename");
            let body = args["body"].as_str().expect("body");
            let path = uploads.join(filename);
            std::fs::write(&path, body).expect("write the upload");
            let mut object = args.as_object().cloned().expect("file args");
            object.remove("filename");
            object.remove("body");
            object.insert("path".into(), json!(path.to_string_lossy()));
            let request: IngestFileRequest = parse(number, op, &Value::Object(object));
            writer.ingest_file(&request).expect("ingest_file").to_json()
        }
        "ingest_message" => {
            let request: IngestMessageRequest = parse(number, op, args);
            writer
                .ingest_message(&request)
                .expect("ingest_message")
                .to_json_brief()
        }
        "ingest_event" => {
            let request: IngestEventRequest = parse(number, op, args);
            writer
                .ingest_event(&request)
                .expect("ingest_event")
                .to_json_brief()
        }
        "record_ingestion" => {
            let record: IngestionRecord = parse(number, op, args);
            writer
                .record_ingestion(&record)
                .expect("record_ingestion")
                .to_json()
        }
        "upsert_nodes" => {
            let nodes: Vec<NodeSpec> = parse(number, op, &args["nodes"]);
            json!(writer.upsert_nodes(&nodes).expect("upsert_nodes"))
        }
        "upsert_edges" => {
            let edges: Vec<EdgeSpec> = parse(number, op, &args["edges"]);
            json!(writer.upsert_edges(&edges).expect("upsert_edges"))
        }
        "curate" => {
            let request: CurateRequest = parse(number, op, args);
            writer.curate(&request).expect("curate")
        }
        "apply_promotions" => writer
            .apply_promotions(optional_ids(args).as_deref())
            .expect("apply_promotions"),
        "reject_promotions" => writer
            .reject_promotions(optional_ids(args).as_deref())
            .expect("reject_promotions"),
        "curate_noise" => {
            let request: CurateNoiseRequest = parse(number, op, args);
            writer.curate_noise(&request).expect("curate_noise")
        }
        "set_node_sensitivity" => writer
            .set_node_sensitivity(
                args["node_id"].as_str().expect("node_id"),
                args["local_only"].as_bool().expect("local_only"),
                args["reason"].as_str(),
            )
            .expect("set_node_sensitivity"),
        "delete_document_tree" => writer
            .delete_document_tree(args["node_id"].as_str().expect("node_id"))
            .expect("delete_document_tree"),
        "set_local_source_watch" => writer
            .set_local_source_watch(
                args["source_id"].as_str().expect("source_id"),
                args["enabled"].as_bool().expect("enabled"),
            )
            .expect("set_local_source_watch"),
        "remove_local_source" => writer
            .remove_local_source(args["source_id"].as_str().expect("source_id"))
            .expect("remove_local_source"),
        "import_graph_data" => {
            let request: ImportRequest = parse(number, op, args);
            writer
                .import_graph_data(&request)
                .expect("import_graph_data")
                .to_json()
        }
        "write_vectors" => writer
            .write_vectors(args["node_id"].as_str().expect("node_id"))
            .to_json(),
        "rebuild_vector_index" => {
            let request: RebuildRequest = parse(number, op, args);
            writer
                .rebuild_vector_index(&request)
                .expect("rebuild_vector_index")
                .to_json()
        }
        other => panic!("step {number}: unknown op `{other}`"),
    }
}

fn path_substitutions(root: &Path, scenario: &Value) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for step in scenario["steps"].as_array().expect("steps") {
        let Some(path) = step["result"]["metadata"]["blob_path"].as_str() else {
            continue;
        };
        let relative = path.strip_prefix("{{WORK}}/").expect("fixture blob path");
        let native = relative
            .split('/')
            .fold(root.to_path_buf(), |path, component| path.join(component));
        let native = native.to_string_lossy().into_owned();
        let quoted = serde_json::to_string(&native).expect("serialize fixture path");
        let escaped = quoted.trim_matches('"');
        if escaped != native {
            pairs.push((escaped.to_owned(), path.to_owned()));
        }
        pairs.push((native, path.to_owned()));
    }
    pairs.push((
        root.to_string_lossy().into_owned(),
        WORK_PLACEHOLDER.to_owned(),
    ));
    pairs
}

fn rewrite_paths(value: &Value, substitutions: &[(String, String)]) -> Value {
    match value {
        Value::String(text) => {
            let mut text = text.clone();
            for (from, to) in substitutions {
                if !from.is_empty() {
                    text = text.replace(from.as_str(), to);
                }
            }
            Value::String(text)
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| rewrite_paths(item, substitutions))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = Map::new();
            for (key, item) in map {
                out.insert(key.clone(), rewrite_paths(item, substitutions));
            }
            Value::Object(out)
        }
        scalar => scalar.clone(),
    }
}
