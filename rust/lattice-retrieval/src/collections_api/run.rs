use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use axum::response::Response;
use lattice_core::viewer_scope::{
    conversation_derived_sql, private_visibility_sql, NODES_V2_OWNER_COLUMNS,
};
use lattice_core::CoreError;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use super::store::{Collection, Owner, Sort, Visibility};
use crate::search_api::handlers::{hybrid_report, HybridRequest};
use crate::search_api::{detail, RetrievalApiState};
use crate::service::{scope_matches, Scope};
use crate::temporal::{SortBy, TemporalRanking};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Acknowledgement {
    pub run_id: String,
    pub revision: i64,
}

pub(super) struct CompletedRun {
    pub id: String,
    pub owner: Owner,
    pub collection: String,
    pub revision: i64,
    pub generation: u64,
    pub watermark: f64,
}

#[derive(Default)]
pub(crate) struct CompletedRuns(Mutex<HashMap<Owner, VecDeque<CompletedRun>>>);

impl CompletedRuns {
    pub(super) fn record(&self, run: CompletedRun) {
        let mut by_owner = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if !by_owner.contains_key(&run.owner) && by_owner.len() >= 256 {
            if let Some(evict) = by_owner.keys().next().cloned() {
                by_owner.remove(&evict);
            }
        }
        let runs = by_owner.entry(run.owner.clone()).or_default();
        if runs.len() >= 128 {
            runs.pop_front();
        }
        runs.push_back(run);
    }

    pub(super) fn watermark(
        &self,
        owner: &Owner,
        collection: &str,
        ack: &Acknowledgement,
        generation: u64,
    ) -> Option<f64> {
        let by_owner = self.0.lock().unwrap_or_else(|error| error.into_inner());
        let runs = by_owner.get(owner)?;
        runs.iter()
            .find(|run| {
                run.owner == *owner
                    && run.collection == collection
                    && run.id == ack.run_id
                    && run.revision == ack.revision
                    && run.generation == generation
            })
            .map(|run| run.watermark)
    }
}

pub(super) async fn search(
    state: &RetrievalApiState,
    scope: Scope,
    saved: &Collection,
) -> Result<Value, Response> {
    let filters = &saved.filters;
    let sort_by = match filters.sort_by {
        Sort::Auto => SortBy::Auto,
        Sort::Newest => SortBy::Newest,
        Sort::Relevance => SortBy::Relevance,
    };
    let request = HybridRequest {
        query: saved.query.clone(),
        limit: 12,
        keyword_limit: 30,
        vector_limit: 30,
        graph_limit: 30,
        expand_depth: 2,
        weights: None,
        image_fusion: false,
        ranking: TemporalRanking::from_env().with_request(
            sort_by,
            filters.include_historical,
            filters.since.clone(),
            filters.until.clone(),
        ),
    };
    hybrid_report(state, scope, request, filters.multi_hop).await
}

pub(super) fn results(
    conn: &Connection,
    scope: &Scope,
    saved: &Collection,
    run_watermark: f64,
    mut report: Value,
) -> Result<Value, CoreError> {
    let candidates = report["matches"]
        .take()
        .as_array_mut()
        .map(std::mem::take)
        .unwrap_or_default();
    let matches = scope_matches(conn, candidates, scope)?;
    let privacy = private_visibility_sql(&NODES_V2_OWNER_COLUMNS);
    let conversation = conversation_derived_sql(&NODES_V2_OWNER_COLUMNS);
    let (nodes, _) = lattice_core::read::read_tables(conn);
    let mut lookup = conn.prepare(&format!(
        "SELECT n.created_at, n.metadata_json, COALESCE((SELECT ({privacy} OR {conversation}) FROM nodes_v2 WHERE id = n.id), 0) FROM {nodes} n WHERE n.id = ?"
    ))?;
    let mut counted = Vec::new();
    let mut new_count = 0;
    for item in matches {
        let Some(id) = item["id"].as_str() else {
            continue;
        };
        let row: Option<(String, Option<String>, bool)> = lookup
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?;
        let Some((created, metadata, private)) = row else {
            continue;
        };
        if saved
            .filters
            .visibility
            .is_some_and(|visibility| (visibility == Visibility::Private) != private)
        {
            continue;
        }
        let metadata: Value = metadata
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let is_new =
            lattice_core::temporal::recording_time(&metadata, &created).is_some_and(|stamp| {
                saved
                    .last_seen_at
                    .is_none_or(|seen| stamp.min(run_watermark) > seen)
            });
        new_count += usize::from(is_new);
        counted.push(json!({
            "id": id,
            "title": item["title"],
            "type": item["type"],
            "summary": item["summary"],
            "is_new": is_new,
        }));
    }
    Ok(
        json!({"matches": counted, "new_count": new_count, "sort_by": report["sort_by"], "temporal": report["temporal"]}),
    )
}

pub(super) fn stale() -> Response {
    detail(
        409,
        "This collection changed or the completed run is no longer available.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn future_recorded_at_is_bounded_by_run_watermark() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE nodes (
                id TEXT PRIMARY KEY,
                type TEXT,
                title TEXT,
                summary TEXT,
                metadata_json TEXT,
                created_at TEXT,
                updated_at TEXT
            );
            CREATE TABLE nodes_v2 (
                id TEXT PRIMARY KEY,
                type TEXT,
                legacy_type TEXT,
                owner_id TEXT,
                workspace_id TEXT,
                visibility TEXT,
                superseded_by TEXT,
                importance_score REAL,
                lifecycle_status TEXT,
                attrs TEXT
            );",
        )
        .unwrap();
        let meta = json!({"temporal": {"recorded_at": "2099-01-01T00:00:00Z"}}).to_string();
        conn.execute(
            "INSERT INTO nodes (id, type, title, summary, metadata_json, created_at, updated_at)
             VALUES ('n1', 'Document', 'T', 'S', ?, '2020-01-01', '2020-01-01')",
            [&meta],
        )
        .unwrap();
        let saved = Collection {
            id: "c1".into(),
            name: "C".into(),
            query: "T".into(),
            filters: super::super::store::Filters::default(),
            pinned: false,
            revision: 1,
            last_seen_at: Some(1_700_000_000.0),
            created_at: 1.0,
            updated_at: 1.0,
        };
        let out = results(
            &conn,
            &Scope::default(),
            &saved,
            1_700_000_000.0,
            json!({"matches": [{"id": "n1", "title": "T", "type": "Document", "summary": "S"}]}),
        )
        .unwrap();
        assert_eq!(out["new_count"], 0);
        assert_eq!(out["matches"][0]["is_new"], false);
    }
}
