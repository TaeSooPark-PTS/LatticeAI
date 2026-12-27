use lattice_knowledge::extract::{ExtractKind, Extractor};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use lattice_egress::text_models::{TextModels, TextPurpose};

use serde_json::{json, Value};

use crate::search_api::{language, ok, Kind, Model, RetrievalApiState};

const INGEST_REQUEST: &[crate::search_api::FieldSpec] = &[
    crate::search_api::required("type", Kind::Str(1)),
    crate::search_api::optional("content", Kind::Str(0)),
    crate::search_api::optional("role", Kind::Str(0)),
    crate::search_api::optional("title", Kind::Str(0)),
    crate::search_api::optional("source", Kind::Str(0)),
    crate::search_api::optional("conversation_id", Kind::Str(0)),
    crate::search_api::optional("user_email", Kind::Str(0)),
    crate::search_api::optional("user_nickname", Kind::Str(0)),
    crate::search_api::optional("visibility", Kind::OptStr),
    crate::search_api::optional("metadata", Kind::Object),
];

async fn embed_one(
    models: &TextModels,
    text: &str,
) -> Option<lattice_store_api::graph::SuppliedVector> {
    if text.trim().is_empty() {
        return None;
    }
    let batch = models
        .embed(&[text.to_string()], TextPurpose::Passage)
        .await
        .ok()?;
    let dim = batch.dimension();
    let model_id = batch.model_id().to_string();
    let values = batch.vectors.into_iter().next()?;
    if values.is_empty() {
        return None;
    }
    Some(lattice_store_api::graph::SuppliedVector {
        model_id,
        dim,
        values,
    })
}

pub(crate) async fn ingest(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let identity = match state.auth().require_user(&headers) {
        Ok(identity) => identity,
        Err(refusal) => return refusal,
    };
    let model = match Model::parse(&body, INGEST_REQUEST) {
        Ok(model) => model,
        Err(refusal) => return refusal,
    };
    let lang = language(&headers);
    let claimed = model.str("user_email");
    if !identity.email.is_empty()
        && !claimed.is_empty()
        && !identity.email.eq_ignore_ascii_case(claimed)
    {
        return crate::search_api::http_error(403, "common.user_mismatch", lang);
    }
    let event_type = model.str("type").trim().to_ascii_lowercase();
    if !matches!(event_type.as_str(), "message" | "ai_response" | "note") {
        return crate::search_api::http_error(400, "graph.unsupported_type", lang);
    }
    let Some(graph) = state.graph().cloned() else {
        return crate::search_api::http_error(503, "capture.ingestion_disabled", lang);
    };
    let effective_user = if identity.email.is_empty() {
        if claimed.is_empty() {
            None
        } else {
            Some(claimed.to_string())
        }
    } else {
        Some(identity.email.clone())
    };
    let allowed = state.scope_for(&identity).allowed_workspaces;
    let workspace = match lattice_auth::workspace_scope_from_request(&headers, None) {
        Some(named) if allowed.as_ref().is_none_or(|ids| ids.contains(&named)) => Some(named),
        Some(_) => return crate::search_api::detail(403, "workspace access denied"),
        None => allowed.as_ref().and_then(default_write_workspace),
    };
    let role = {
        let given = model.str("role");
        if given.is_empty() {
            if event_type == "ai_response" {
                "assistant".into()
            } else {
                "user".into()
            }
        } else {
            given.to_string()
        }
    };
    let title = model.str("title").to_string();
    let content = model.str("content").to_string();
    let source = {
        let given = model.str("source");
        if given.is_empty() {
            "mcp".into()
        } else {
            given.to_string()
        }
    };
    let conversation_id = {
        let given = model.str("conversation_id");
        if given.is_empty() {
            None
        } else {
            Some(given.to_string())
        }
    };
    let nickname = {
        let given = model.str("user_nickname");
        if given.is_empty() {
            None
        } else {
            Some(given.to_string())
        }
    };
    let mut metadata = model
        .get("metadata")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let requested_visibility = lattice_store_api::graph::normalize_visibility(
        model.get("visibility").and_then(Value::as_str),
    )
    .or_else(|| {
        lattice_store_api::graph::normalize_visibility(
            metadata.get("visibility").and_then(Value::as_str),
        )
    });
    let is_note = event_type == "note";
    let extract_text = if is_note {
        if title.is_empty() {
            content.clone()
        } else {
            format!("{title}\n{content}")
        }
    } else {
        content.clone()
    };
    let extract_kind = if is_note {
        ExtractKind::Document
    } else {
        ExtractKind::Message
    };
    let extracted = Extractor::new(state.seam())
        .extract(&extract_text, extract_kind)
        .await;
    extracted.record(&mut metadata);
    let extracted = extracted.reply;
    let embedding = embed_one(state.text_models(), &extract_text).await;
    let native_agrees = match (embedding.as_ref(), state.graph()) {
        (Some(vector), Some(graph)) => {
            vector.model_id == graph.embedder().model_id() && vector.dim == graph.embedder().dim()
        }
        (None, _) => true,
        (Some(_), None) => true,
    };
    let outcome = match tokio::task::spawn_blocking(move || {
        if is_note {
            let mut request = lattice_store_api::graph::IngestContentRequest {
                source_type: "note".into(),
                title,
                text: content,
                source_uri: Some(source),
                owner: effective_user,
                workspace_id: workspace,
                visibility: requested_visibility.clone(),
                conversation_id,
                metadata,
                concepts: extracted.concepts,
                triples: extracted.triples,
                semantic: extracted.semantic,
                embedding: embedding.clone(),
                ..Default::default()
            };
            request.node_type = Some("Document".into());
            graph.ingest_content(&request)
        } else {
            let mut raw = metadata.clone();
            raw.insert("type".into(), json!(event_type));
            raw.insert("title".into(), json!(title));
            raw.insert("content".into(), json!(content));
            let request = lattice_store_api::graph::IngestMessageRequest {
                role,
                content,
                user_email: effective_user,
                user_nickname: nickname,
                source: Some(source),
                conversation_id,
                workspace_id: workspace,
                raw: Some(raw),
                concepts: extracted.concepts,
                triples: extracted.triples,
                semantic: extracted.semantic,
                embedding,
                ..Default::default()
            };
            graph.ingest_message(&request)
        }
    })
    .await
    {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => return crate::search_api::detail(500, &error.to_string()),
        Err(error) => return crate::search_api::detail(500, &error.to_string()),
    };
    if native_agrees {
        if let Some(graph) = state.graph().cloned() {
            let node_id = outcome
                .to_json()
                .get("node_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if !node_id.is_empty() {
                let _ = tokio::task::spawn_blocking(move || graph.write_vectors(&node_id)).await;
            }
        }
    }
    ok(&outcome.to_json())
}

fn default_write_workspace(allowed: &std::collections::BTreeSet<String>) -> Option<String> {
    allowed
        .get(lattice_graph_store::DEFAULT_WORKSPACE_ID)
        .or_else(|| allowed.iter().next())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unscoped_ingest_stays_personal_even_when_another_workspace_sorts_first() {
        let allowed = ["org-1", "personal"].map(str::to_string).into();
        assert_eq!(
            default_write_workspace(&allowed).as_deref(),
            Some("personal")
        );
    }
}
