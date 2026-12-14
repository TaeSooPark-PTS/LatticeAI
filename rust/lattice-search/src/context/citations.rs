use super::*;

pub fn evidence_label(item: &Value) -> String {
    let status = item
        .get("temporal")
        .and_then(|temporal| temporal.get("status"))
        .or_else(|| item.get("status"))
        .and_then(Value::as_str)
        .filter(|status| !status.is_empty())
        .unwrap_or("active");
    let updated = item
        .get("updated_at")
        .and_then(Value::as_str)
        .filter(|stamp| !stamp.is_empty())
        .unwrap_or("unknown");
    format!("[updated: {updated} | status: {status}]")
}

pub(super) fn string_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(other) if truthy(other) => crate::shape::py_str(other),
        _ => String::new(),
    }
}

pub(super) fn memories_section(payload: &Value, limit: i64) -> Section {
    let results: Vec<&Value> = payload
        .get("results")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| item.get("source").and_then(Value::as_str) == Some("workspace"))
                .take(limit.max(0) as usize)
                .collect()
        })
        .unwrap_or_default();
    let mut lines = Vec::new();
    let mut provenance = Vec::new();
    for item in results {
        let kind = item.get("kind").filter(|value| truthy(value));
        let kind_text = kind.map(string_of_ref).unwrap_or_else(|| "memory".into());
        lines.push(format!(
            "- ({kind_text}) {}",
            string_of(item.get("snippet"))
        ));
        let mut record = Map::new();
        record.insert("id".into(), item.get("id").cloned().unwrap_or(Value::Null));
        record.insert(
            "kind".into(),
            item.get("kind").cloned().unwrap_or(Value::Null),
        );
        record.insert(
            "score".into(),
            item.get("score").cloned().unwrap_or(Value::Null),
        );
        provenance.push(Value::Object(record));
    }
    Section {
        name: "User memories",
        source: "memory",
        content: lines.join("\n"),
        provenance,
        truncated: false,
    }
}

pub(super) fn string_of_ref(value: &Value) -> String {
    string_of(Some(value))
}

pub(super) fn artifacts_section(payload: &Value) -> Section {
    let rows: Vec<&Value> = payload
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|item| item.is_object() && item.get("path").map(truthy).unwrap_or(false))
                .take(10)
                .collect()
        })
        .unwrap_or_default();
    let mut lines = Vec::new();
    let mut provenance = Vec::new();
    for item in &rows {
        let path = string_of(item.get("path"));
        let at = item.get("at").filter(|value| truthy(value));
        lines.push(match at {
            Some(at) => format!("- {path} ({})", string_of_ref(at)),
            None => format!("- {path}"),
        });
        let mut record = Map::new();
        record.insert(
            "path".into(),
            item.get("path").cloned().unwrap_or(Value::Null),
        );
        record.insert(
            "run_id".into(),
            item.get("run_id").cloned().unwrap_or(Value::Null),
        );
        provenance.push(Value::Object(record));
    }
    Section {
        name: "Files created in this conversation",
        source: "artifacts",
        content: lines.join("\n"),
        provenance,
        truncated: false,
    }
}

pub(super) fn knowledge_section(
    payload: &Value,
    limit: i64,
    parents: &BTreeMap<String, ChunkParentRow>,
    annotate: bool,
) -> Section {
    let label = |item: &Value| {
        if annotate {
            format!("{} ", evidence_label(item))
        } else {
            String::new()
        }
    };
    let empty: Vec<Value> = Vec::new();
    let matches = payload
        .get("matches")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    let mut lines = Vec::new();
    let mut provenance: Vec<Value> = Vec::new();
    let mut emitted_parents: BTreeMap<String, usize> = BTreeMap::new();
    for item in matches.iter().take(limit.max(0) as usize) {
        let parent = crate::context_parents::parent_id_of(item)
            .and_then(|id| parents.get(id).map(|row| (id.to_string(), row)));
        if let Some((parent_id, row)) = parent {
            if let Some(slot) = emitted_parents.get(&parent_id) {
                if let Some(Value::Object(record)) = provenance.get_mut(*slot) {
                    if let Some(Value::Array(children)) = record.get_mut("children") {
                        children.push(item.get("id").cloned().unwrap_or(Value::Null));
                    }
                }
                continue;
            }
            let title = item
                .get("title")
                .filter(|value| truthy(value))
                .or_else(|| item.get("id").filter(|value| truthy(value)))
                .map(string_of_ref)
                .unwrap_or_else(|| "item".to_string());
            let body =
                truncate_to_tokens(row.text.trim(), crate::context_parents::MAX_PARENT_TOKENS);
            lines.push(format!("- {}{title}: {body}", label(item)));
            let mut record = Map::new();
            record.insert("id".into(), item.get("id").cloned().unwrap_or(Value::Null));
            record.insert(
                "score".into(),
                item.get("score").cloned().unwrap_or(Value::Null),
            );
            record.insert(
                "sources".into(),
                item.get("sources").cloned().unwrap_or(Value::Null),
            );
            record.insert("parent_id".into(), Value::String(parent_id.clone()));
            record.insert(
                "children".into(),
                Value::Array(vec![item.get("id").cloned().unwrap_or(Value::Null)]),
            );
            emitted_parents.insert(parent_id, provenance.len());
            provenance.push(Value::Object(record));
            continue;
        }
        let title = item
            .get("title")
            .filter(|value| truthy(value))
            .or_else(|| item.get("id").filter(|value| truthy(value)))
            .map(string_of_ref)
            .unwrap_or_else(|| "item".to_string());
        let body_source = item
            .get("summary")
            .filter(|value| truthy(value))
            .or_else(|| item.get("snippet").filter(|value| truthy(value)));
        let body = truncate_chars(&body_source.map(string_of_ref).unwrap_or_default(), 400);
        lines.push(if body.is_empty() {
            format!("- {}{title}", label(item))
        } else {
            format!("- {}{title}: {body}", label(item))
        });
        let mut record = Map::new();
        record.insert("id".into(), item.get("id").cloned().unwrap_or(Value::Null));
        record.insert(
            "score".into(),
            item.get("score").cloned().unwrap_or(Value::Null),
        );
        record.insert(
            "sources".into(),
            item.get("sources").cloned().unwrap_or(Value::Null),
        );
        provenance.push(Value::Object(record));
    }
    if annotate && !lines.is_empty() {
        lines.insert(0, EVIDENCE_RULES.to_string());
    }
    Section {
        name: "Knowledge",
        source: "knowledge",
        content: lines.join("\n"),
        provenance,
        truncated: false,
    }
}
