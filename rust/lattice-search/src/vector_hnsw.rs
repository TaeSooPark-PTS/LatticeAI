use lattice_base::embeddings::LocalEmbeddingModel;
use lattice_base::store::CoreError;
use lattice_graph_store::read::{vector_row_from, VectorRow, VECTOR_ROW_SELECT};
use lattice_store_api::epoch::GLOBAL_SCOPE;
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::hnsw::{query_fenced, FenceState, FencedCandidates};
use crate::service::Scope;
use crate::vector::{
    recall_report_custom, vector_match, BackendSelection, BRUTE_FORCE_BACKEND, VECTOR_INDEX_ENV,
};

/// Limits a statement over the stored embeddings to the given items.
///
/// The unary plus keeps SQLite from looking up the model instead, which every embedding shares.
pub(crate) fn by_item(select_sql: &str, placeholders: &str) -> String {
    let unindexed = select_sql
        .replace("WHERE ve.embedding_model", "WHERE +ve.embedding_model")
        .replace("AND ve.embedding_dim", "AND +ve.embedding_dim");
    format!("{unindexed} AND ve.item_id IN ({placeholders})")
}

pub fn load_rows(
    conn: &Connection,
    model_id: &str,
    dim: i64,
    ids: &[String],
) -> Result<Vec<VectorRow>, CoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = by_item(VECTOR_ROW_SELECT, &placeholders);
    let mut params: Vec<&dyn rusqlite::ToSql> = vec![&model_id, &dim];
    for id in ids {
        params.push(id);
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(params.as_slice(), vector_row_from)?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

fn sort_key(item: &Map<String, Value>) -> (f64, String) {
    (
        item.get("score").and_then(Value::as_f64).unwrap_or(0.0),
        item.get("updated_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    )
}

pub(crate) fn candidates(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    vector: &[f64],
    count: i64,
    scope: Option<&Scope>,
) -> Result<FencedCandidates, String> {
    let found = query_fenced(
        conn,
        model_id,
        dim,
        vector,
        count as usize,
        fence_scope(scope),
    )?;
    if found.ids.is_empty() {
        return Err("native HNSW returned no candidates".into());
    }
    Ok(found)
}

/// A reader of exactly one workspace is only affected by that workspace's commits.
fn fence_scope(scope: Option<&Scope>) -> &str {
    let mut allowed = scope
        .filter(|scope| !scope.include_legacy_global)
        .and_then(|scope| scope.allowed_workspaces.as_ref())
        .into_iter()
        .flatten();
    match (allowed.next(), allowed.next()) {
        (Some(only), None) => only,
        _ => GLOBAL_SCOPE,
    }
}

/// Describes an index that lagged behind the store, or `None` when it was up to date.
pub(crate) fn fence_report(state: FenceState) -> Option<Value> {
    let scored = match state {
        FenceState::Current => return None,
        FenceState::Merged { rows } => rows,
        FenceState::Pending { scored } => scored,
    };
    Some(serde_json::json!({ "state": state.as_str(), "scored_rows": scored }))
}

pub(crate) struct SearchQuery<'a> {
    pub text: &'a str,
    pub vector: &'a [f64],
    pub limit: i64,
    pub min_score: f64,
    pub total: i64,
}

pub(crate) fn try_hnsw(
    conn: &Connection,
    model: &LocalEmbeddingModel,
    query: SearchQuery<'_>,
) -> Result<Value, String> {
    let FencedCandidates {
        ids,
        index_size: size,
        state,
    } = candidates(
        conn,
        model.model_id(),
        model.dim(),
        query.vector,
        candidate_k(query.limit),
        None,
    )?;
    let rows = load_rows(conn, model.model_id(), model.dim() as i64, &ids)
        .map_err(|error| format!("rescore: {error}"))?;
    if rows.len() < query.limit.min(query.total) as usize {
        return Err("native HNSW returned too few available candidates".into());
    }
    let mut scored: Vec<Map<String, Value>> = Vec::new();
    for row in &rows {
        let stored = model.decode(&row.embedding, row.embedding_dim.map(|d| d as usize));
        let score = model
            .similarity(query.vector, &stored)
            .map_err(|error| format!("rescore: {error}"))?;
        if score < query.min_score {
            continue;
        }
        scored.push(vector_match(row, score));
    }
    scored.sort_by(|a, b| {
        sort_key(b)
            .partial_cmp(&sort_key(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    scored.truncate(query.limit as usize);

    let candidate_count = rows.len() as i64;
    let selection = native_selection();
    let recall = recall_report_custom(
        &selection.backend,
        Some(candidate_count),
        query.total,
        candidate_count,
        Some(&format!(
            "approximate recall via HNSW ({candidate_count} candidates of {}); \
             ordering is exact over the candidate set",
            query.total
        )),
        false,
    );

    let mut out = Map::new();
    out.insert("query".into(), Value::String(query.text.to_string()));
    out.insert(
        "embedding_model".into(),
        Value::String(model.model_id().to_string()),
    );
    out.insert("embedding_dim".into(), Value::from(model.dim() as i64));
    out.insert(
        "matches".into(),
        Value::Array(scored.into_iter().map(Value::Object).collect()),
    );
    out.insert("recall".into(), recall);
    let mut index = selection.as_json().as_object().cloned().unwrap_or_default();
    index.insert("candidates".into(), Value::from(candidate_count));
    index.insert("index_size".into(), Value::from(size));
    if let Some(report) = fence_report(state) {
        index.insert("fence".into(), report);
    }
    out.insert("index".into(), Value::Object(index));
    Ok(Value::Object(out))
}

fn candidate_k(limit: i64) -> i64 {
    (limit * 8).clamp(64, 256)
}

pub(crate) fn native_selection() -> BackendSelection {
    BackendSelection {
        requested: "hnsw".into(),
        name: "hnsw+rescore".into(),
        backend: "native-hnsw+rescore".into(),
        approx: true,
        exhaustive: false,
        detail: None,
    }
}

pub fn fallback_selection(reason: &str) -> BackendSelection {
    BackendSelection {
        requested: "hnsw".into(),
        name: "brute".into(),
        backend: BRUTE_FORCE_BACKEND.into(),
        approx: false,
        exhaustive: true,
        detail: Some(format!(
            "{VECTOR_INDEX_ENV}=hnsw fell back to the exact scan: {reason}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_k_oversamples_and_is_capped() {
        assert_eq!(candidate_k(10), 80);
        assert_eq!(candidate_k(1), 64);
        assert_eq!(candidate_k(80), 256);
    }

    #[test]
    fn fallback_names_the_reason() {
        let json = fallback_selection("index unavailable").as_json();
        assert_eq!(json["requested"], "hnsw");
        assert_eq!(json["name"], "brute");
        assert_eq!(json["honored"], false);
        assert!(json["detail"]
            .as_str()
            .unwrap()
            .contains("fell back to the exact scan: index unavailable"));
    }
}
