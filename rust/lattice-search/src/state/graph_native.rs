use lattice_base::store::CoreError;
use lattice_knowledge::graph_write::types::{
    CurateNoiseRequest, CurateRequest, ImportRequest, IngestEventRequest, RebuildRequest,
};
use lattice_knowledge::graph_write::GraphWriter;
use serde_json::{json, Map, Value};

pub fn is_writer_op(op: &str) -> bool {
    matches!(
        op,
        "curate"
            | "curate_noise"
            | "apply_pending_promotions"
            | "reject_pending_promotions"
            | "rebuild_vector_index"
            | "ingest_event"
            | "set_node_sensitivity"
            | "import_graph_data"
            | "delete_document_tree"
            | "set_local_source_watch"
            | "remove_local_source"
            | "stamp_contradiction"
    )
}

pub fn dispatch(graph: &GraphWriter, op: &str, args: &Value) -> Result<Value, CoreError> {
    match op {
        "curate" => {
            let request = CurateRequest {
                max_documents: int(args, "max_documents", 200),
                max_new_nodes: int(args, "max_new_nodes", 8),
                review_mode: args.get("review_mode").and_then(Value::as_bool),
                overlay: Default::default(),
            };
            graph.curate(&request)
        }
        "curate_noise" => {
            let request: CurateNoiseRequest =
                serde_json::from_value(args.clone()).unwrap_or_default();
            graph.curate_noise(&request)
        }
        "apply_pending_promotions" => {
            let ids = string_list(args.get("ids"));
            graph.apply_promotions(ids.as_deref())
        }
        "reject_pending_promotions" => {
            let ids = string_list(args.get("ids"));
            graph.reject_promotions(ids.as_deref())
        }
        "rebuild_vector_index" => {
            let request: RebuildRequest = serde_json::from_value(args.clone()).unwrap_or_default();
            graph.rebuild_vector_index(&request).map(|o| o.to_json())
        }
        "ingest_event" => {
            let request: IngestEventRequest =
                serde_json::from_value(args.clone()).unwrap_or_default();
            graph.ingest_event(&request).map(|o| o.to_json())
        }
        "set_node_sensitivity" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let local_only = args
                .get("local_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let reason = args.get("reason").and_then(Value::as_str);
            graph.set_node_sensitivity(node_id, local_only, reason)
        }
        "import_graph_data" => {
            let data = args
                .get("data")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_else(Map::new);
            let request = ImportRequest {
                data,
                mode: args
                    .get("mode")
                    .and_then(Value::as_str)
                    .unwrap_or("merge")
                    .to_string(),
                dry_run: args
                    .get("dry_run")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            graph.import_graph_data(&request).map(|o| o.to_json())
        }
        "delete_document_tree" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            graph.delete_document_tree(node_id)
        }
        "set_local_source_watch" => {
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let enabled = args.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            graph.set_local_source_watch(source_id, enabled)
        }
        "remove_local_source" => {
            let source_id = args
                .get("source_id")
                .and_then(Value::as_str)
                .unwrap_or_default();
            graph.remove_local_source(source_id)
        }
        "stamp_contradiction" => stamp_contradiction(graph, args),
        other => Err(CoreError::InvalidRequest(format!(
            "graph mutation op not allowed: {other}"
        ))),
    }
}

type TemporalEdit<'a> = (&'a str, Option<&'a str>, Option<&'a str>, Option<&'a str>);

fn stamp_contradiction(graph: &GraphWriter, args: &Value) -> Result<Value, CoreError> {
    let older = args
        .get("older_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let newer = args
        .get("newer_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let moment = args.get("at").and_then(Value::as_str).unwrap_or_default();
    let resolution = args
        .get("resolution")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let plan: Vec<TemporalEdit<'_>> = match resolution {
        "keep_old" => vec![(newer, None, Some(moment), Some(older))],
        "replace" => vec![
            (older, None, Some(moment), Some(newer)),
            (newer, Some(moment), None, None),
        ],
        _ => vec![
            (older, None, Some(moment), None),
            (newer, Some(moment), None, None),
        ],
    };
    let mut applied: Vec<Value> = Vec::new();
    for (node_id, valid_from, valid_to, superseded_by) in plan {
        let updated = graph.stamp_node_validity(node_id, valid_from, valid_to, superseded_by)?;
        let mut stamp = Map::new();
        stamp.insert("node_id".into(), json!(node_id));
        if let Some(value) = valid_to {
            stamp.insert("valid_to".into(), json!(value));
        }
        if let Some(value) = superseded_by {
            stamp.insert("superseded_by".into(), json!(value));
        }
        if let Some(value) = valid_from {
            stamp.insert("valid_from".into(), json!(value));
        }
        stamp.insert("updated".into(), json!(updated));
        applied.push(Value::Object(stamp));
    }
    Ok(Value::Array(applied))
}

pub fn status_for(error: &CoreError) -> u16 {
    match error {
        CoreError::InvalidRequest(_) => 400,
        _ => 500,
    }
}

pub fn error_body(error: &CoreError) -> Value {
    json!({ "detail": error.to_string() })
}

fn int(args: &Value, key: &str, default: i64) -> i64 {
    args.get(key).and_then(Value::as_i64).unwrap_or(default)
}

fn string_list(value: Option<&Value>) -> Option<Vec<String>> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        ),
        _ => None,
    }
}
