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

pub(super) struct Passage<'a> {
    pub item: &'a Value,
    pub title: String,
    pub body: &'a str,
    pub record: Value,
}

pub(super) fn passages<'a>(
    payload: &'a Value,
    limit: i64,
    parents: &'a BTreeMap<String, ChunkParentRow>,
) -> Vec<Passage<'a>> {
    let mut rows: Vec<Passage<'_>> = Vec::new();
    let mut emitted = BTreeMap::<&str, usize>::new();
    for item in payload["matches"]
        .as_array()
        .into_iter()
        .flatten()
        .take(limit.max(0) as usize)
    {
        let parent = crate::context_parents::parent_id_of(item).and_then(|id| parents.get(id));
        let mut record =
            serde_json::json!({"id":item["id"],"score":item["score"],"sources":item["sources"]});
        let body = if let Some(row) = parent {
            if let Some(&slot) = emitted.get(row.id.as_str()) {
                if let Some(children) = rows[slot].record["children"].as_array_mut() {
                    children.push(item["id"].clone());
                }
                continue;
            }
            emitted.insert(&row.id, rows.len());
            record["parent_id"] = Value::from(row.id.as_str());
            record["children"] = serde_json::json!([item["id"]]);
            row.text.trim()
        } else {
            item["summary"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| item["snippet"].as_str())
                .unwrap_or_default()
        };
        let title = item
            .get("title")
            .filter(|v| truthy(v))
            .or_else(|| item.get("id").filter(|v| truthy(v)))
            .map(string_of_ref)
            .unwrap_or_else(|| "item".into());
        rows.push(Passage {
            item,
            title,
            body,
            record,
        });
    }
    rows
}

pub(super) fn knowledge_section(
    payload: &Value,
    limit: i64,
    parents: &BTreeMap<String, ChunkParentRow>,
    annotate: bool,
) -> Section {
    let rows = passages(payload, limit, parents);
    let mut lines = Vec::new();
    let mut provenance = Vec::new();
    if annotate && !rows.is_empty() {
        lines.push(EVIDENCE_RULES.to_string());
    }
    for row in rows {
        let label = if annotate {
            format!("{} ", evidence_label(row.item))
        } else {
            String::new()
        };
        let body = if row.record["parent_id"].is_string() {
            truncate_to_tokens(row.body, crate::context_parents::MAX_PARENT_TOKENS)
        } else {
            truncate_chars(row.body, 400)
        };
        let mut line = format!("- {label}{}", row.title);
        if !body.is_empty() {
            line.push_str(": ");
            line.push_str(&body);
        }
        lines.push(line);
        provenance.push(row.record);
    }
    Section {
        name: "Knowledge",
        source: "knowledge",
        content: lines.join("\n"),
        provenance,
        truncated: false,
    }
}
