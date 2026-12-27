use rusqlite::{OptionalExtension, Transaction};
use serde_json::{json, Map, Value};

use lattice_base::store::CoreError;

use super::vectors::RebuildOutcome;
use super::GraphWriter;
use super::{pyaux::json_of, pyaux::py_str, pyaux::truthy};
use lattice_base::runtime::sha256_text;
use lattice_store_api::graph::{
    EdgeSpec, ImportRequest, IngestionRecord, NodeSpec, RebuildRequest,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenanceReceipt {
    pub id: String,
    pub node_id: String,
    pub created_at: String,
}

impl ProvenanceReceipt {
    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "node_id": self.node_id, "created_at": self.created_at})
    }
}

#[derive(Debug, Clone)]
pub struct ImportOutcome {
    pub mode: String,
    pub nodes: usize,
    pub edges: usize,
    pub chunks: usize,
    pub knowledge_sources: usize,
    pub provenance: usize,
    pub chunk_parents: usize,
    pub dry_run: bool,
    pub imported: bool,
    pub index: Option<RebuildOutcome>,
}

impl ImportOutcome {
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("mode".into(), json!(self.mode));
        map.insert("nodes".into(), json!(self.nodes));
        map.insert("edges".into(), json!(self.edges));
        map.insert("chunks".into(), json!(self.chunks));
        map.insert("knowledge_sources".into(), json!(self.knowledge_sources));
        map.insert("provenance".into(), json!(self.provenance));
        if self.chunk_parents > 0 {
            map.insert("chunk_parents".into(), json!(self.chunk_parents));
        }
        if self.dry_run {
            map.insert("dry_run".into(), json!(true));
        }
        if self.imported {
            map.insert("imported".into(), json!(true));
        }
        Value::Object(map)
    }
}

impl GraphWriter {
    pub fn record_ingestion(
        &self,
        record: &IngestionRecord,
    ) -> Result<ProvenanceReceipt, CoreError> {
        let now = self.clock.now_iso();
        let basis = format!(
            "{}|{}|{}|{}|{}",
            record.node_id,
            record.content_hash.clone().unwrap_or_default(),
            record.source_type,
            record.source_uri.clone().unwrap_or_default(),
            record.pipeline,
        );
        let prov_id = format!("prov:{}", &sha256_text(&basis)[..24]);
        self.write_txn(|txn| {
            txn.prepare_cached("INSERT INTO ingestion_provenance( \
                   id, node_id, source_type, source_uri, content_hash, title, pipeline, \
                   owner, workspace_id, captured_at, modified_at, embedded, linked, \
                   duplicate, agent_used, chunk_count, permissions_json, metadata_json, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET node_id = excluded.node_id, source_type = excluded.source_type, source_uri = excluded.source_uri, content_hash = excluded.content_hash, title = excluded.title, pipeline = excluded.pipeline, \
           owner = excluded.owner, workspace_id = excluded.workspace_id, captured_at = excluded.captured_at, modified_at = excluded.modified_at, embedded = excluded.embedded, linked = excluded.linked, \
           duplicate = excluded.duplicate, agent_used = excluded.agent_used, chunk_count = excluded.chunk_count, permissions_json = excluded.permissions_json, metadata_json = excluded.metadata_json, created_at = excluded.created_at")?.execute(rusqlite::params![
                    prov_id,
                    record.node_id,
                    record.source_type,
                    record.source_uri,
                    record.content_hash,
                    record.title,
                    record.pipeline,
                    record.owner,
                    record.workspace_id,
                    record.captured_at,
                    record.modified_at,
                    i64::from(record.embedded),
                    i64::from(record.linked),
                    i64::from(record.duplicate),
                    record.agent_used,
                    record.chunk_count,
                    json_of(&record.permissions),
                    json_of(&record.metadata),
                    now,
                ])?;
            Ok(())
        })?;
        Ok(ProvenanceReceipt {
            id: prov_id,
            node_id: record.node_id.clone(),
            created_at: now,
        })
    }

    pub fn scoped_note_metadata(
        conn: &rusqlite::Connection,
        uri: &str,
        owner: Option<&str>,
        workspace: Option<&str>,
    ) -> rusqlite::Result<Option<(String, Option<String>)>> {
        conn.query_row(
            "SELECT p.id, p.metadata_json FROM ingestion_provenance p
             JOIN nodes n ON n.id = p.node_id
             WHERE p.source_uri = ?1 AND p.source_type = 'note'
               AND json_extract(n.metadata_json,'$.superseded_by') IS NULL
               AND COALESCE(NULLIF(p.owner,''),json_extract(n.metadata_json,'$.owner'),'') = ?2
               AND COALESCE(NULLIF(p.workspace_id,''),NULLIF(json_extract(n.metadata_json,'$.workspace_id'),''),'personal') = ?3
               AND COALESCE(json_extract(n.metadata_json,'$.owner'),'') = ?2
               AND COALESCE(NULLIF(json_extract(n.metadata_json,'$.workspace_id'),''),'personal') = ?3
             ORDER BY p.created_at DESC, p.id DESC LIMIT 1",
            rusqlite::params![uri,owner.unwrap_or_default(),workspace.unwrap_or("personal")],
            |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional()
    }

    pub fn update_ingestion_metadata(
        &self,
        source_uri: &str,
        patch: &Map<String, Value>,
    ) -> Result<bool, CoreError> {
        self.update_note_metadata(source_uri, patch, None, None)
    }

    pub fn update_note_metadata(
        &self,
        source_uri: &str,
        patch: &Map<String, Value>,
        owner: Option<&str>,
        workspace: Option<&str>,
    ) -> Result<bool, CoreError> {
        if source_uri.is_empty() || patch.is_empty() {
            return Ok(false);
        }
        let uri = source_uri.to_string();
        let patch = patch.clone();
        self.write_txn(move |txn| {
            let row = Self::scoped_note_metadata(txn, &uri, owner, workspace)?;
            let Some((id, raw)) = row else {
                return Ok(false);
            };
            let mut meta: Map<String, Value> = raw
                .as_deref()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .and_then(|value| value.as_object().cloned())
                .unwrap_or_default();
            for (key, value) in &patch {
                meta.insert(key.clone(), value.clone());
            }
            let n = txn.execute(
                "UPDATE ingestion_provenance SET metadata_json = ?1 WHERE id = ?2",
                rusqlite::params![json_of(&meta), id],
            )?;
            Ok(n > 0)
        })
    }

    pub fn import_graph_data(&self, request: &ImportRequest) -> Result<ImportOutcome, CoreError> {
        let nodes = array_of(&request.data, "nodes");
        let edges = array_of(&request.data, "edges");
        let chunks = array_of(&request.data, "chunks");
        let sources = array_of(&request.data, "knowledge_sources");
        let provenance = array_of(&request.data, "provenance");
        let parents = array_of(&request.data, "chunk_parents");

        if let Some(header) = request.data.get("header").and_then(Value::as_object) {
            if let Some(incoming) = header.get("graph_schema_version").and_then(Value::as_i64) {
                if incoming > super::schema::GRAPH_SCHEMA_VERSION {
                    return Err(CoreError::InvalidRequest(format!(
                        "Artifact graph_schema_version {incoming} is newer than this \
                         build ({}); refusing to import.",
                        super::schema::GRAPH_SCHEMA_VERSION
                    )));
                }
            }
        }

        let mut outcome = ImportOutcome {
            mode: request.mode.clone(),
            nodes: nodes.len(),
            edges: edges.len(),
            chunks: chunks.len(),
            knowledge_sources: sources.len(),
            provenance: provenance.len(),
            chunk_parents: parents.len(),
            dry_run: request.dry_run,
            imported: false,
            index: None,
        };
        if request.dry_run {
            return Ok(outcome);
        }

        let now = self.clock.now_iso();
        self.write_txn(|txn| {
            if request.mode == "replace" {
                super::outbox::regenerate_lineage(txn)?;
                super::chunk_parents::clear_chunk_parents(txn)?;
                for table in [
                    "local_file_index",
                    "knowledge_sources",
                    "chunks",
                    "edges",
                    "nodes",
                    "vector_embeddings",
                ] {
                    txn.execute_batch(&format!("DELETE FROM {table}"))?;
                }
                txn.execute_batch("DELETE FROM edges_v2; DELETE FROM nodes_v2;")?;
                if crate::bm25_stats::bm25_node_stats_exists(txn) {
                    txn.execute_batch("DELETE FROM bm25_node_stats;")?;
                }
            }
            for node in &nodes {
                let Some(node) = node.as_object() else {
                    continue;
                };
                self.upsert_node(
                    txn,
                    &NodeSpec {
                        id: text_of(node, "id"),
                        node_type: text_of(node, "type"),
                        title: optional_text(node, "title").unwrap_or_default(),
                        summary: optional_text(node, "summary").unwrap_or_default(),
                        metadata: lattice_base::pytext::safe_loads(
                            node.get("metadata_json").and_then(Value::as_str),
                        ),
                        raw: lattice_base::pytext::safe_loads(
                            node.get("raw_json").and_then(Value::as_str),
                        ),
                        owner: None,
                        workspace_id: None,
                        visibility: None,
                    },
                )?;
            }
            super::chunk_parents::import_chunk_parents(txn, &parents)?;
            for chunk in &chunks {
                let Some(chunk) = chunk.as_object() else {
                    continue;
                };
                self.restore_missing_chunk_node(txn, chunk, None, None)?;
                self.upsert_chunk(
                    txn,
                    &text_of(chunk, "id"),
                    &text_of(chunk, "source_node"),
                    &optional_text(chunk, "text").unwrap_or_default(),
                    &lattice_base::pytext::safe_loads(
                        chunk.get("metadata_json").and_then(Value::as_str),
                    ),
                )?;
            }
            for edge in &edges {
                let Some(edge) = edge.as_object() else {
                    continue;
                };
                let meta = lattice_base::pytext::safe_loads(
                    edge.get("metadata_json").and_then(Value::as_str),
                );
                let legacy_label = meta
                    .get("legacy_label")
                    .filter(|value| truthy(value))
                    .map(py_str)
                    .or_else(|| optional_text(edge, "type").filter(|value| !value.is_empty()));
                self.upsert_edge(
                    txn,
                    &EdgeSpec {
                        from_node: text_of(edge, "from_node"),
                        to_node: text_of(edge, "to_node"),
                        edge_type: text_of(edge, "type"),
                        weight: edge
                            .get("weight")
                            .and_then(Value::as_f64)
                            .filter(|value| *value != 0.0)
                            .unwrap_or(1.0),
                        metadata: meta,
                        legacy_label,
                    },
                )?;
            }
            for source in &sources {
                let Some(source) = source.as_object() else {
                    continue;
                };
                txn.execute(
                    "INSERT INTO knowledge_sources( \
                       id, root_path, os_type, drive_id, label, status, include_ocr, \
                       watch_enabled, consent_json, created_at, updated_at, last_scanned_at) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                     ON CONFLICT(id) DO UPDATE SET root_path = CASE WHEN EXISTS( \
                         SELECT 1 FROM knowledge_sources AS other \
                         WHERE other.root_path = excluded.root_path AND other.id <> excluded.id) \
                       THEN knowledge_sources.root_path ELSE excluded.root_path END, \
                       os_type = excluded.os_type, drive_id = excluded.drive_id, label = excluded.label, status = excluded.status, include_ocr = excluded.include_ocr, \
                       watch_enabled = excluded.watch_enabled, consent_json = excluded.consent_json, created_at = excluded.created_at, updated_at = excluded.updated_at, last_scanned_at = excluded.last_scanned_at \
                     ON CONFLICT(root_path) DO UPDATE SET os_type = excluded.os_type, drive_id = excluded.drive_id, label = excluded.label, status = excluded.status, \
                       include_ocr = excluded.include_ocr, watch_enabled = excluded.watch_enabled, consent_json = excluded.consent_json, created_at = excluded.created_at, updated_at = excluded.updated_at, last_scanned_at = excluded.last_scanned_at",
                    rusqlite::params![
                        text_of(source, "id"),
                        text_of(source, "root_path"),
                        text_of(source, "os_type"),
                        optional_text(source, "drive_id"),
                        optional_text(source, "label"),
                        optional_text(source, "status")
                            .filter(|value| !value.is_empty())
                            .unwrap_or_else(|| "active".into()),
                        int_of(source, "include_ocr"),
                        int_of(source, "watch_enabled"),
                        optional_text(source, "consent_json")
                            .filter(|value| !value.is_empty())
                            .unwrap_or_else(|| "{}".into()),
                        optional_text(source, "created_at")
                            .filter(|value| !value.is_empty())
                            .unwrap_or_else(|| now.clone()),
                        optional_text(source, "updated_at")
                            .filter(|value| !value.is_empty())
                            .unwrap_or_else(|| now.clone()),
                        optional_text(source, "last_scanned_at"),
                    ],
                )?;
            }
            for record in &provenance {
                let Some(record) = record.as_object() else {
                    continue;
                };
                insert_provenance_row(txn, record, &now)?;
            }
            Ok(())
        })?;
        if request.mode == "replace" {
            self.store.with_read_conn(super::outbox::serve_lineage)?;
        }
        outcome.imported = true;
        outcome.index = Some(self.rebuild_vector_index(&RebuildRequest {
            full: false,
            include_nodes: true,
            include_chunks: true,
        })?);
        Ok(outcome)
    }
}

impl GraphWriter {
    pub(super) fn restore_missing_chunk_node(
        &self,
        txn: &Transaction<'_>,
        chunk: &Map<String, Value>,
        owner: Option<&str>,
        workspace_id: Option<&str>,
    ) -> Result<(), CoreError> {
        let chunk_id = text_of(chunk, "id");
        if self.node_exists(txn, &chunk_id)? {
            return Ok(());
        }
        let source_node = text_of(chunk, "source_node");
        let document: Option<(String, String)> = txn
            .query_row(
                "SELECT title, metadata_json FROM nodes WHERE id = ?1",
                rusqlite::params![source_node],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((title, document_metadata)) = document else {
            return Ok(());
        };
        let mut metadata =
            lattice_base::pytext::safe_loads(chunk.get("metadata_json").and_then(Value::as_str));
        metadata.insert("source_node".into(), json!(source_node));
        if let Some(workspace) =
            lattice_base::pytext::safe_loads(Some(&document_metadata)).get("workspace_id")
        {
            metadata.insert("workspace_id".into(), workspace.clone());
        }
        let position = metadata.get("index").and_then(Value::as_u64).unwrap_or(0) + 1;
        let text = optional_text(chunk, "text").unwrap_or_default();
        self.upsert_node(
            txn,
            &NodeSpec {
                id: chunk_id.clone(),
                node_type: "Chunk".into(),
                title: format!("{title} chunk {position}"),
                summary: lattice_base::pytext::truncate_chars(&text, 500),
                metadata,
                owner: owner.map(str::to_string),
                workspace_id: workspace_id.map(str::to_string),
                ..NodeSpec::default()
            },
        )?;
        self.upsert_edge(
            txn,
            &EdgeSpec {
                from_node: source_node,
                to_node: chunk_id,
                edge_type: "포함함".into(),
                weight: 1.0,
                metadata: Map::new(),
                legacy_label: None,
            },
        )?;
        Ok(())
    }
}

pub(super) fn insert_provenance_row(
    txn: &Transaction<'_>,
    record: &Map<String, Value>,
    now: &str,
) -> Result<(), CoreError> {
    txn.execute(
        "INSERT INTO ingestion_provenance( \
           id, node_id, source_type, source_uri, content_hash, title, pipeline, \
           owner, workspace_id, captured_at, modified_at, embedded, linked, \
           duplicate, agent_used, chunk_count, permissions_json, metadata_json, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET node_id = excluded.node_id, source_type = excluded.source_type, source_uri = excluded.source_uri, content_hash = excluded.content_hash, title = excluded.title, pipeline = excluded.pipeline, \
           owner = excluded.owner, workspace_id = excluded.workspace_id, captured_at = excluded.captured_at, modified_at = excluded.modified_at, embedded = excluded.embedded, linked = excluded.linked, \
           duplicate = excluded.duplicate, agent_used = excluded.agent_used, chunk_count = excluded.chunk_count, permissions_json = excluded.permissions_json, metadata_json = excluded.metadata_json, created_at = excluded.created_at",
        rusqlite::params![
            text_of(record, "id"),
            text_of(record, "node_id"),
            text_of(record, "source_type"),
            optional_text(record, "source_uri"),
            optional_text(record, "content_hash"),
            optional_text(record, "title"),
            optional_text(record, "pipeline")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "import".into()),
            optional_text(record, "owner"),
            optional_text(record, "workspace_id"),
            optional_text(record, "captured_at"),
            optional_text(record, "modified_at"),
            int_of(record, "embedded"),
            int_of(record, "linked"),
            int_of(record, "duplicate"),
            optional_text(record, "agent_used"),
            int_of(record, "chunk_count"),
            optional_text(record, "permissions_json")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "{}".into()),
            optional_text(record, "metadata_json")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "{}".into()),
            optional_text(record, "created_at")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| now.to_string()),
        ],
    )?;
    Ok(())
}

pub(super) fn array_of(data: &Map<String, Value>, key: &str) -> Vec<Value> {
    data.get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub(super) fn text_of(map: &Map<String, Value>, key: &str) -> String {
    map.get(key).map(py_str).unwrap_or_default()
}

pub(super) fn optional_text(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).filter(|value| !value.is_null()).map(py_str)
}

fn int_of(map: &Map<String, Value>, key: &str) -> i64 {
    match map.get(key) {
        Some(Value::Bool(flag)) => i64::from(*flag),
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
        Some(Value::String(text)) => text.parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}
