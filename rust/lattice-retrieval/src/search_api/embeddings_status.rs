use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_knowledge::text_models::EMBEDDING_UNAVAILABLE;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};

use super::{ok, RetrievalApiState};

pub const RECOMMENDED_EMBEDDING_MODEL: &str = "google/embeddinggemma-2";
pub const RECOMMENDED_EMBEDDING_PROFILE: &str = "onnx:embeddinggemma-2";
pub const AVAILABLE_PROVIDERS: [&str; 4] = ["onnx", "ollama", "openai", "hash"];

pub(super) async fn embeddings_status(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = state.guard(&headers) {
        return refusal;
    }
    let active = state.text_models().active_embedding().await;
    let index = match state.require_graph() {
        Ok(store) => {
            let model = active.as_ref().map(|contract| contract.model_id.clone());
            store
                .read(move |conn| Ok(index_report(conn, model.as_deref())))
                .await
                .unwrap_or_else(|_| json!({}))
        }
        Err(_) => json!({}),
    };
    ok(&status_payload(active.as_ref(), index))
}

pub fn status_payload(active: Option<&EmbeddingIndexContract>, index: Value) -> Value {
    let last_indexed_at = index.get("last_indexed_at").cloned().unwrap_or(Value::Null);
    let mut payload = match active {
        Some(contract) => {
            let fallback = contract.is_hash_fallback();
            let grade = if fallback { "fallback" } else { "production" };
            json!({
                "provider": contract.provider,
                "requested_provider": contract.provider,
                "active_provider": contract.provider,
                "model": contract.model_id,
                "model_id": contract.model_id,
                "dimensions": contract.dimension,
                "grade": grade,
                "state": grade,
                "fell_back": false,
                "health": {"status": "ok", "detail": ""},
                "semantic": !fallback,
                "identity": format!("{}:{}", contract.model_id, contract.dimension),
                "detail": "",
            })
        }
        None => json!({
            "provider": "none",
            "requested_provider": "onnx",
            "active_provider": Value::Null,
            "model": Value::Null,
            "model_id": Value::Null,
            "dimensions": Value::Null,
            "grade": "unavailable",
            "state": "unavailable",
            "fell_back": false,
            "health": {"status": "unavailable", "detail": EMBEDDING_UNAVAILABLE},
            "semantic": false,
            "identity": Value::Null,
            "detail": EMBEDDING_UNAVAILABLE,
        }),
    };
    if let Some(object) = payload.as_object_mut() {
        object.insert("detected".into(), json!({}));
        object.insert("last_indexed_at".into(), last_indexed_at);
        object.insert("index".into(), index);
        object.insert("available_providers".into(), json!(AVAILABLE_PROVIDERS));
        object.insert(
            "recommended_model".into(),
            json!(RECOMMENDED_EMBEDDING_MODEL),
        );
        object.insert(
            "recommended_profile".into(),
            json!(RECOMMENDED_EMBEDDING_PROFILE),
        );
    }
    payload
}

pub fn index_report(conn: &Connection, active_model: Option<&str>) -> Value {
    let totals: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT COUNT(*), MAX(indexed_at) FROM vector_embeddings",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((indexed, last_indexed_at)) = totals else {
        return json!({});
    };
    let current: i64 = match active_model {
        Some(model) => conn
            .query_row(
                "SELECT COUNT(*) FROM vector_embeddings WHERE embedding_model = ?1",
                [model],
                |row| row.get(0),
            )
            .unwrap_or(0),
        None => 0,
    };
    let stale = if active_model.is_some() {
        indexed - current
    } else {
        0
    };
    let status = if active_model.is_none() {
        "unavailable"
    } else if stale > 0 {
        "needs_reindex"
    } else {
        "ready"
    };
    json!({
        "status": status,
        "indexed_items": indexed,
        "ready_items": current,
        "stale_items": stale,
        "embedding_model": active_model,
        "last_indexed_at": last_indexed_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn_with_vectors(models: &[&str]) -> Connection {
        let conn = Connection::open_in_memory().expect("db");
        conn.execute(
            "CREATE TABLE vector_embeddings (item_id TEXT, embedding_model TEXT, indexed_at TEXT)",
            [],
        )
        .expect("table");
        for (idx, model) in models.iter().enumerate() {
            conn.execute(
                "INSERT INTO vector_embeddings VALUES (?1, ?2, ?3)",
                rusqlite::params![format!("n{idx}"), model, format!("2026-12-0{}", idx + 1)],
            )
            .expect("row");
        }
        conn
    }

    #[test]
    fn nothing_installed_reports_unavailable_and_recommends_the_onnx_model() {
        let payload = status_payload(None, json!({}));
        assert_eq!(payload["state"], "unavailable");
        assert_eq!(payload["semantic"], false);
        assert_eq!(payload["health"]["status"], "unavailable");
        assert_eq!(payload["recommended_model"], RECOMMENDED_EMBEDDING_MODEL);
        assert_eq!(payload["available_providers"][0], "onnx");
    }

    #[test]
    fn a_native_model_is_production_and_mismatched_rows_are_stale() {
        let contract = EmbeddingIndexContract::from_semantic("onnx", "onnx:e5-small:384", 384);
        let conn = conn_with_vectors(&["onnx:e5-small:384", "lattice-local-hash-v1:384"]);
        let index = index_report(&conn, Some("onnx:e5-small:384"));
        assert_eq!(index["status"], "needs_reindex");
        assert_eq!(index["stale_items"], 1);
        assert_eq!(index["ready_items"], 1);
        let payload = status_payload(Some(&contract), index);
        assert_eq!(payload["state"], "production");
        assert_eq!(payload["semantic"], true);
        assert_eq!(payload["identity"], "onnx:e5-small:384:384");
        assert_eq!(payload["last_indexed_at"], "2026-12-02");
    }

    #[test]
    fn a_hash_contract_is_reported_as_fallback() {
        let contract =
            EmbeddingIndexContract::from_semantic("hash", "lattice-local-hash-v1:384", 384);
        let payload = status_payload(Some(&contract), json!({}));
        assert_eq!(payload["state"], "fallback");
        assert_eq!(payload["semantic"], false);
    }

    #[test]
    fn a_graph_without_vectors_table_has_an_empty_index_report() {
        let conn = Connection::open_in_memory().expect("db");
        assert_eq!(index_report(&conn, None), json!({}));
        let conn = conn_with_vectors(&[]);
        assert_eq!(index_report(&conn, None)["status"], "unavailable");
    }
}
