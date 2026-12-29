use serde_json::{json, Map, Value};

use lattice_base::pytext::{clean_text, truncate_chars};
use lattice_base::store::CoreError;

use super::super::identity::foreign_owner;
use super::super::pyaux::scoped_slug_id;
use super::super::{revision::RevisionReplace, GraphWriter};
use super::IngestOutcome;
use lattice_base::runtime::sha256_text;
use lattice_store_api::graph::{normalize_visibility, EdgeSpec, IngestContentRequest, NodeSpec};

pub type RevisionHook<'a> = dyn FnMut(&rusqlite::Transaction<'_>, &str, &[String], &[String]) -> Result<usize, CoreError>
    + 'a;

impl GraphWriter {
    pub fn ingest_content(
        &self,
        request: &IngestContentRequest,
    ) -> Result<IngestOutcome, CoreError> {
        self.replace_document_revision(request, &RevisionReplace::default())
            .map(|revision| revision.ingest)
    }

    pub fn ingest_content_with(
        &self,
        request: &IngestContentRequest,
        after_write: &mut RevisionHook<'_>,
    ) -> Result<(IngestOutcome, usize), CoreError> {
        let source_type = if request.source_type.is_empty() {
            "text".to_string()
        } else {
            request.source_type.clone()
        };
        let text = request.text.clone();
        let title_source = if !request.title.is_empty() {
            request.title.clone()
        } else if let Some(uri) = request.source_uri.as_deref().filter(|v| !v.is_empty()) {
            uri.to_string()
        } else {
            source_type.clone()
        };
        let title = {
            let cleaned = truncate_chars(&clean_text(&title_source), 240);
            if cleaned.is_empty() {
                source_type.clone()
            } else {
                cleaned
            }
        };
        let captured_at = request
            .captured_at
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| self.clock.now_iso());
        let explicit_visibility =
            normalize_visibility(request.visibility.as_deref()).or_else(|| {
                normalize_visibility(request.metadata.get("visibility").and_then(Value::as_str))
            });
        let is_private = explicit_visibility.as_deref() == Some("private");
        let content_hash = sha256_text(&format!(
            "{source_type}|{}|{text}",
            request.source_uri.clone().unwrap_or_default()
        ));
        let owner_scope_suffix = if is_private {
            match request
                .owner
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                Some(own) => format!("|private:{}", own.to_lowercase()),
                None => "|private".to_string(),
            }
        } else {
            String::new()
        };
        let identity_hash = sha256_text(&format!(
            "{}|{content_hash}{owner_scope_suffix}",
            request
                .workspace_id
                .clone()
                .filter(|w| !w.is_empty())
                .unwrap_or_else(|| "legacy-global".into())
        ));
        let mut content_id = format!("webdoc:{}", &identity_hash[..24]);
        let node_type = request
            .node_type
            .clone()
            .unwrap_or_else(|| "Document".into());
        let workspace = request.workspace_id.as_deref().filter(|w| !w.is_empty());

        let mut node_meta = Map::new();
        node_meta.insert("source_type".into(), json!(source_type));
        node_meta.insert("source_uri".into(), json!(request.source_uri));
        node_meta.insert("content_hash".into(), json!(content_hash));
        node_meta.insert("title".into(), json!(title));
        node_meta.insert("captured_at".into(), json!(captured_at));
        node_meta.insert("modified_at".into(), json!(request.modified_at));
        node_meta.insert("owner".into(), json!(request.owner));
        node_meta.insert("workspace_id".into(), json!(request.workspace_id));
        node_meta.insert(
            "permissions".into(),
            Value::Object(request.permissions.clone()),
        );
        node_meta.insert("chars".into(), json!(text.chars().count()));
        for (key, value) in &request.metadata {
            node_meta.insert(key.clone(), value.clone());
        }
        if let Some(vis) = explicit_visibility.as_deref() {
            node_meta.insert("visibility".into(), json!(vis));
        }
        super::super::frontmatter::stamp_frontmatter(&mut node_meta, &text);
        let node_visibility = explicit_visibility.clone().filter(|vis| vis == "private");
        let event_visibility = explicit_visibility
            .clone()
            .unwrap_or_else(|| super::super::ingest_visibility(&node_type, &node_meta));

        let mut chunk_ids: Vec<String> = Vec::new();
        let mut hook_result = 0usize;
        let (source_node_id, duplicate) = self.write_txn(|txn| {
            if source_type == "note"
                && !is_private
                && matches!(
                    request.workspace_id.as_deref(),
                    None | Some("" | "personal")
                )
            {
                if let Some(owner) = request.owner.as_deref().filter(|owner| !owner.is_empty()) {
                    let scoped = format!(
                        "webdoc:{}",
                        &sha256_text(&format!("{identity_hash}|owner:{owner}"))[..24]
                    );
                    if self.node_exists(txn, &scoped)?
                        || foreign_owner(txn, &content_id, Some(owner))?.is_some()
                    {
                        content_id = scoped;
                    }
                }
            }
            let duplicate = self.node_exists(txn, &content_id)?;
            if foreign_owner(txn, &content_id, request.owner.as_deref())?.is_some() {
                return Ok((None, true));
            }
            self.upsert_node_with_vector(
                txn,
                &NodeSpec {
                    id: content_id.clone(),
                    node_type: node_type.clone(),
                    title: title.clone(),
                    summary: truncate_chars(if text.is_empty() { &title } else { &text }, 500),
                    metadata: node_meta.clone(),
                    raw: node_meta.clone(),
                    owner: request.owner.clone(),
                    workspace_id: request.workspace_id.clone(),
                    visibility: node_visibility.clone(),
                },
                request.embedding.as_ref(),
            )?;
            let mut source_extra = Map::new();
            source_extra.insert("owner".into(), json!(request.owner));
            source_extra.insert("workspace_id".into(), json!(request.workspace_id));
            let source_node_id = self.attach_source_node(
                txn,
                &content_id,
                &source_type,
                request.source_uri.as_deref(),
                Some(&title),
                Some(&content_hash),
                Some(&captured_at),
                source_extra,
            )?;
            if let Some(owner) = request.owner.as_deref().filter(|v| !v.is_empty()) {
                let person_id = scoped_slug_id("person", owner, workspace);
                let mut person_meta = Map::new();
                person_meta.insert("email".into(), json!(owner));
                person_meta.insert("workspace_id".into(), json!(request.workspace_id));
                self.upsert_node(
                    txn,
                    &NodeSpec {
                        id: person_id.clone(),
                        node_type: "Person".into(),
                        title: owner.to_string(),
                        metadata: person_meta,
                        owner: request.owner.clone(),
                        workspace_id: request.workspace_id.clone(),
                        ..NodeSpec::default()
                    },
                )?;
                self.upsert_edge(
                    txn,
                    &EdgeSpec {
                        from_node: person_id,
                        to_node: content_id.clone(),
                        edge_type: "업로드함".into(),
                        weight: 1.0,
                        metadata: Map::new(),
                        legacy_label: None,
                    },
                )?;
            }
            if let Some(conversation) = request.conversation_id.as_deref().filter(|v| !v.is_empty())
            {
                let conv_id = scoped_slug_id("conversation", conversation, workspace);
                let mut conv_meta = Map::new();
                conv_meta.insert("conversation_id".into(), json!(conversation));
                conv_meta.insert("workspace_id".into(), json!(request.workspace_id));
                self.upsert_node(
                    txn,
                    &NodeSpec {
                        id: conv_id.clone(),
                        node_type: "Chat".into(),
                        title: conversation.to_string(),
                        metadata: conv_meta,
                        owner: request.owner.clone(),
                        workspace_id: request.workspace_id.clone(),
                        ..NodeSpec::default()
                    },
                )?;
                self.upsert_edge(
                    txn,
                    &EdgeSpec {
                        from_node: conv_id,
                        to_node: content_id.clone(),
                        edge_type: "언급함".into(),
                        weight: 0.8,
                        metadata: Map::new(),
                        legacy_label: None,
                    },
                )?;
            }
            let parent_ids = super::super::chunk_parents::write_chunk_parents(
                txn,
                &content_id,
                &request.parents,
                &captured_at,
            )?;
            chunk_ids = self.write_chunks(
                txn,
                &request.chunks,
                &content_id,
                |index| format!("{title} chunk {}", index + 1),
                request.owner.as_deref(),
                request.workspace_id.as_deref(),
                node_visibility.as_deref(),
                true,
                &parent_ids,
            )?;
            hook_result = after_write(txn, &content_id, &chunk_ids, &parent_ids)?;
            let concept_ids = self.write_concepts(
                txn,
                &request.concepts,
                |_| {
                    let mut metadata = Map::new();
                    metadata.insert("auto_extracted".into(), json!(true));
                    metadata.insert("source_type".into(), json!(source_type));
                    metadata.insert("workspace_id".into(), json!(request.workspace_id));
                    metadata
                },
                &content_id,
                "포함함",
                0.8,
                Map::new(),
                request.owner.as_deref(),
                request.workspace_id.as_deref(),
                node_visibility.as_deref(),
            )?;
            self.write_triples(txn, &request.triples, &concept_ids)?;
            for item in &request.semantic {
                let sem_id = format!(
                    "{}:{}",
                    item.item_type.to_lowercase(),
                    &sha256_text(&format!("{content_id}:{}:{}", item.item_type, item.title))[..24]
                );
                let mut metadata = Map::new();
                metadata.insert("auto_extracted".into(), json!(true));
                metadata.insert("source_node".into(), json!(content_id));
                metadata.insert("workspace_id".into(), json!(request.workspace_id));
                if node_visibility.as_deref() == Some("private") {
                    metadata.insert("visibility".into(), json!("private"));
                }
                self.upsert_node(
                    txn,
                    &NodeSpec {
                        id: sem_id.clone(),
                        node_type: item.item_type.clone(),
                        title: item.title.clone(),
                        summary: item.summary.clone(),
                        metadata,
                        raw: item.raw.clone(),
                        owner: request.owner.clone(),
                        workspace_id: request.workspace_id.clone(),
                        visibility: node_visibility.clone(),
                    },
                )?;
                self.upsert_edge(
                    txn,
                    &EdgeSpec {
                        from_node: content_id.clone(),
                        to_node: sem_id,
                        edge_type: "포함함".into(),
                        weight: 0.9,
                        metadata: Map::new(),
                        legacy_label: None,
                    },
                )?;
            }
            if let Some(vector) = request
                .embedding
                .as_ref()
                .filter(|v| !v.values.is_empty())
                .or_else(|| {
                    request
                        .chunks
                        .iter()
                        .find_map(|c| c.embedding.as_ref().filter(|v| !v.values.is_empty()))
                })
            {
                let dim = if vector.dim > 0 {
                    vector.dim
                } else {
                    vector.values.len()
                };
                let model_id = if vector.model_id.is_empty() {
                    self.embedder.model_id().to_string()
                } else {
                    vector.model_id.clone()
                };
                let contract =
                    lattice_base::inference::embedding_contract::EmbeddingIndexContract::from_parts(
                        None, model_id, dim,
                    );
                let _ = Self::record_index_contract_in_txn(txn, &contract)?;
            }
            Ok((Some(source_node_id), duplicate))
        })?;
        if !duplicate {
            self.notify_ingest(super::super::BrainIngestEvent {
                node_id: content_id.clone(),
                title,
                source_type,
                workspace_id: workspace
                    .unwrap_or(crate::read::DEFAULT_WORKSPACE_ID)
                    .to_string(),
                owner: request.owner.clone(),
                visibility: event_visibility,
                duplicate,
            });
        }
        Ok((
            IngestOutcome {
                node_id: content_id,
                node_type,
                source_node_id,
                content_hash: Some(content_hash),
                sha256: None,
                chunk_count: chunk_ids.len(),
                chunk_ids,
                duplicate,
                captured_at: Some(captured_at),
                metadata: None,
            },
            hook_result,
        ))
    }
}
