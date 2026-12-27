use serde_json::{json, Map, Value};
use std::collections::HashMap;

use lattice_base::inference::embedding_contract::EmbeddingIndexContract;
use lattice_base::pytext::{clean_text, round_to, safe_loads};
use lattice_base::store::CoreError;

use super::primitives::vector_text_for_node;
use super::GraphWriter;
use super::{pyaux::json_of, pyaux::py_float_repr};
use lattice_base::runtime::sha256_text;
use lattice_store_api::graph::{RebuildRequest, SuppliedVector, VectorItem};

#[derive(Debug, Clone, PartialEq)]
pub struct RebuildOutcome {
    pub status: String,
    pub operation_id: String,
    pub full: bool,
    pub items_total: usize,
    pub items_indexed: usize,
    pub items_skipped: usize,
    pub duration_ms: f64,
    pub embedding_model: String,
    pub embedding_dim: usize,
}

impl RebuildOutcome {
    pub fn to_json(&self) -> Value {
        json!({
            "status": self.status,
            "operation_id": self.operation_id,
            "full": self.full,
            "items_total": self.items_total,
            "items_indexed": self.items_indexed,
            "items_skipped": self.items_skipped,
            "duration_ms": self.duration_ms,
            "embedding_model": self.embedding_model,
            "embedding_dim": self.embedding_dim,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IncrementalOutcome {
    pub node_id: String,
    pub items_total: usize,
    pub items_indexed: usize,
    pub items_skipped: usize,
    pub status: String,
    pub detail: Option<String>,
    pub duration_ms: Option<f64>,
    pub embedding_model: Option<String>,
    pub semantic: bool,
    pub reindex_required: bool,
    pub contract: Option<EmbeddingIndexContract>,
}

impl IncrementalOutcome {
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("node_id".into(), json!(self.node_id));
        map.insert("items_total".into(), json!(self.items_total));
        map.insert("items_indexed".into(), json!(self.items_indexed));
        map.insert("items_skipped".into(), json!(self.items_skipped));
        map.insert("status".into(), json!(self.status));
        if let Some(detail) = &self.detail {
            map.insert("detail".into(), json!(detail));
        }
        if let Some(duration) = self.duration_ms {
            map.insert("duration_ms".into(), json!(duration));
        }
        if let Some(model) = &self.embedding_model {
            map.insert("embedding_model".into(), json!(model));
        }
        Value::Object(map)
    }
}

struct WriteVectorsResult {
    total: usize,
    indexed: usize,
    skipped: usize,
    model_id: String,
    contract: EmbeddingIndexContract,
    reindex_required: bool,
}

struct PreparedVectorItem<'a> {
    item: VectorItem,
    supplied: Option<&'a SuppliedVector>,
    precomputed_native: Option<Vec<f64>>,
}

impl GraphWriter {
    pub fn write_vectors(&self, node_id: &str) -> IncrementalOutcome {
        self.write_vectors_with(node_id, &[])
    }

    pub fn write_vectors_with(
        &self,
        node_id: &str,
        supplied: &[(String, SuppliedVector)],
    ) -> IncrementalOutcome {
        let node_id = node_id.trim().to_string();
        let started = self.clock.perf_counter();
        if node_id.is_empty() {
            return IncrementalOutcome {
                node_id,
                items_total: 0,
                items_indexed: 0,
                items_skipped: 0,
                status: "skipped".into(),
                detail: Some("node_id required".into()),
                duration_ms: None,
                embedding_model: None,
                semantic: false,
                reindex_required: false,
                contract: None,
            };
        }
        match self.write_vectors_inner(&node_id, supplied) {
            Ok(Some(res)) => IncrementalOutcome {
                node_id,
                items_total: res.total,
                items_indexed: res.indexed,
                items_skipped: res.skipped,
                status: if res.indexed > 0 {
                    "indexed".into()
                } else {
                    "noop".into()
                },
                detail: None,
                duration_ms: Some(self.elapsed_ms(started)),
                embedding_model: Some(res.model_id),
                semantic: res.contract.is_semantic(),
                reindex_required: res.reindex_required,
                contract: Some(res.contract),
            },
            Ok(None) => IncrementalOutcome {
                node_id,
                items_total: 0,
                items_indexed: 0,
                items_skipped: 0,
                status: "skipped".into(),
                detail: Some("node not found".into()),
                duration_ms: None,
                embedding_model: None,
                semantic: false,
                reindex_required: false,
                contract: None,
            },
            Err(error) => IncrementalOutcome {
                node_id,
                items_total: 0,
                items_indexed: 0,
                items_skipped: 0,
                status: "failed".into(),
                detail: Some(error.to_string()),
                duration_ms: Some(self.elapsed_ms(started)),
                embedding_model: None,
                semantic: false,
                reindex_required: false,
                contract: None,
            },
        }
    }

    fn resolve_supplied_contract(
        &self,
        supplied: &[(String, SuppliedVector)],
    ) -> Result<Option<EmbeddingIndexContract>, CoreError> {
        let mut resolved: Option<EmbeddingIndexContract> = None;
        for (_, vector) in supplied {
            if vector.values.is_empty() {
                continue;
            }
            let dim = if vector.dim > 0 {
                vector.dim
            } else {
                vector.values.len()
            };
            let model_id = if vector.model_id.trim().is_empty() {
                self.embedder.model_id().to_string()
            } else {
                vector.model_id.trim().to_string()
            };
            let contract = EmbeddingIndexContract::from_parts(None, model_id, dim);
            contract.validate_vector(&vector.values)?;
            if let Some(first) = &resolved {
                if !first.is_compatible_with(&contract) {
                    return Err(CoreError::InvalidRequest(format!(
                        "supplied vectors mix incompatible embedding contracts: {} ({}) vs {} ({})",
                        first.model_id, first.dimension, contract.model_id, contract.dimension
                    )));
                }
            } else {
                resolved = Some(contract);
            }
        }
        Ok(resolved)
    }

    fn write_vectors_inner(
        &self,
        node_id: &str,
        supplied: &[(String, SuppliedVector)],
    ) -> Result<Option<WriteVectorsResult>, CoreError> {
        let supplied_contract = self.resolve_supplied_contract(supplied)?;
        let items = self
            .store
            .with_read_conn(|conn| self.collect_vector_items(conn, node_id))?;
        let Some(items) = items else {
            return Ok(None);
        };
        let allow_native_fallback = match &supplied_contract {
            Some(contract) => {
                contract.model_id == self.embedder.model_id()
                    && contract.dimension == self.embedder.dim()
            }
            None => true,
        };
        let prepared = self.prepare_vectors(items, supplied, allow_native_fallback);
        let effective_contract = supplied_contract
            .clone()
            .unwrap_or_else(|| self.embedder.contract());
        let effective_model_id = effective_contract.model_id.clone();

        self.write_txn(|txn| {
            let mut indexed = 0usize;
            let mut skipped = 0usize;
            for entry in &prepared {
                let wrote = if entry.supplied.is_some() || allow_native_fallback {
                    self.upsert_vector_item_with_precomputed(
                        txn,
                        &entry.item,
                        entry.supplied,
                        entry.precomputed_native.as_deref(),
                    )?
                } else {
                    false
                };
                if wrote {
                    indexed += 1;
                } else {
                    skipped += 1;
                }
            }
            let mut reindex_required = false;
            if let Some(contract) = &supplied_contract {
                if indexed > 0 {
                    reindex_required = Self::record_index_contract_in_txn(txn, contract)?;
                } else {
                    reindex_required = Self::has_conflicting_vectors(txn, contract)?;
                }
            } else if indexed > 0 && self.embedder_fingerprint(txn)?.is_none() {
                self.write_embedder_fingerprint(txn)?;
            }
            Ok(Some(WriteVectorsResult {
                total: prepared.len(),
                indexed,
                skipped,
                model_id: effective_model_id,
                contract: effective_contract,
                reindex_required,
            }))
        })
    }

    fn collect_vector_items(
        &self,
        conn: &rusqlite::Connection,
        node_id: &str,
    ) -> Result<Option<Vec<VectorItem>>, CoreError> {
        let row: Option<(String, String, String, Option<String>, String)> = conn
            .query_row(
                "SELECT id, type, title, summary, metadata_json FROM nodes WHERE id=?",
                rusqlite::params![node_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .ok();
        let Some((id, node_type, title, summary, metadata_json)) = row else {
            return Ok(None);
        };
        let mut items: Vec<VectorItem> = Vec::new();
        if node_type != "Chunk" {
            let metadata = safe_loads(Some(&metadata_json));
            let text = vector_text_for_node(&title, summary.as_deref().unwrap_or(""), &metadata);
            if !text.is_empty() {
                let mut item_metadata = Map::new();
                item_metadata.insert("node_type".into(), json!(node_type));
                for (key, value) in &metadata {
                    item_metadata.insert(key.clone(), value.clone());
                }
                items.push(VectorItem {
                    item_id: id.clone(),
                    item_type: "node".into(),
                    source_node: id.clone(),
                    text,
                    metadata: item_metadata,
                });
            }
        }
        {
            let mut statement = conn.prepare(
                "SELECT c.id, c.source_node AS parent_source_node, c.text, c.metadata_json \
                 FROM chunks c JOIN nodes n ON n.id=c.id \
                 WHERE c.source_node=? ORDER BY c.created_at ASC, c.id ASC",
            )?;
            let rows = statement.query_map(rusqlite::params![node_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (chunk_id, parent, chunk_text, metadata_json) = row?;
                let text = clean_text(&super::chunk_parents::chunk_index_text_json(
                    chunk_text.as_deref().unwrap_or(""),
                    Some(&metadata_json),
                ));
                if text.is_empty() {
                    continue;
                }
                let mut metadata = safe_loads(Some(&metadata_json));
                metadata.insert("parent_source_node".into(), json!(parent));
                items.push(VectorItem {
                    item_id: chunk_id.clone(),
                    item_type: "chunk".into(),
                    source_node: chunk_id,
                    text,
                    metadata,
                });
            }
        }
        Ok(Some(items))
    }

    fn prepare_vectors<'a>(
        &self,
        items: Vec<VectorItem>,
        supplied: &'a [(String, SuppliedVector)],
        allow_native_fallback: bool,
    ) -> Vec<PreparedVectorItem<'a>> {
        use lattice_base::pytext::truncate_chars;
        let mut by_id = HashMap::with_capacity(supplied.len());
        for (id, vector) in supplied {
            if allow_native_fallback || !vector.values.is_empty() {
                by_id.entry(id.as_str()).or_insert(vector);
            }
        }
        items
            .into_iter()
            .map(|item| {
                let supplied = by_id.get(item.item_id.as_str()).copied();
                let precomputed_native = if supplied.is_none() && allow_native_fallback {
                    let text = clean_text(&item.text);
                    (text.chars().count() >= 2)
                        .then(|| self.embedder.embed(&truncate_chars(&text, 50_000)))
                } else {
                    None
                };
                PreparedVectorItem {
                    item,
                    supplied,
                    precomputed_native,
                }
            })
            .collect()
    }

    pub fn rebuild_vector_index(
        &self,
        request: &RebuildRequest,
    ) -> Result<RebuildOutcome, CoreError> {
        let op_id = format!(
            "vector-op:{}",
            &sha256_text(&format!(
                "{}:{}",
                py_float_repr(self.clock.unix_time()),
                self.clock.pid()
            ))[..24]
        );
        let requested_at = self.clock.now_iso();
        let started = self.clock.perf_counter();
        let operation = if request.full {
            "rebuild_full"
        } else {
            "rebuild_incremental"
        };
        let items = self.store.with_read_conn(|conn| {
            self.iter_vector_source_items(conn, request.include_nodes, request.include_chunks)
        })?;
        let total = items.len();
        let known = if request.full {
            HashMap::new()
        } else {
            self.store
                .with_read_conn(|conn| self.vector_text_hashes(conn))?
        };
        let mut to_embed = Vec::new();
        let mut skipped = 0usize;
        for item in items {
            let hash = sha256_text(&clean_text(&item.text));
            if known.get(&item.item_id) == Some(&hash) {
                skipped += 1;
                continue;
            }
            to_embed.push(item);
        }
        let prepared = self.prepare_vectors(to_embed, &[], true);
        let outcome = self.write_txn(|txn| {
            let mut opening = Map::new();
            opening.insert("include_nodes".into(), json!(request.include_nodes));
            opening.insert("include_chunks".into(), json!(request.include_chunks));
            txn.execute(
                "INSERT INTO vector_index_operations( \
                   id, operation, status, requested_at, started_at, metadata_json) \
                 VALUES (?, ?, 'running', ?, ?, ?)",
                rusqlite::params![
                    op_id,
                    operation,
                    requested_at,
                    requested_at,
                    json_of(&opening)
                ],
            )?;
            if request.full {
                let mut filters: Vec<&str> = Vec::new();
                if request.include_nodes {
                    filters.push("'node'");
                }
                if request.include_chunks {
                    filters.push("'chunk'");
                }
                if !filters.is_empty() {
                    txn.execute_batch(&format!(
                        "DELETE FROM vector_embeddings WHERE item_type IN ({})",
                        filters.join(",")
                    ))?;
                }
            }
            let mut indexed = 0usize;
            for entry in &prepared {
                if self.upsert_vector_item_with_precomputed(
                    txn,
                    &entry.item,
                    entry.supplied,
                    entry.precomputed_native.as_deref(),
                )? {
                    indexed += 1;
                } else {
                    skipped += 1;
                }
            }
            let duration_ms = self.elapsed_ms(started);
            let mut closing = Map::new();
            closing.insert("include_nodes".into(), json!(request.include_nodes));
            closing.insert("include_chunks".into(), json!(request.include_chunks));
            closing.insert("duration_ms".into(), json!(duration_ms));
            closing.insert("embedding_model".into(), json!(self.embedder.model_id()));
            closing.insert("embedding_dim".into(), json!(self.embedder.dim()));
            txn.execute(
                "UPDATE vector_index_operations \
                 SET status='completed', completed_at=?, items_total=?, \
                     items_indexed=?, items_skipped=?, metadata_json=? \
                 WHERE id=?",
                rusqlite::params![
                    self.clock.now_iso(),
                    total as i64,
                    indexed as i64,
                    skipped as i64,
                    json_of(&closing),
                    op_id,
                ],
            )?;
            self.write_embedder_fingerprint(txn)?;
            Ok(RebuildOutcome {
                status: "completed".into(),
                operation_id: op_id.clone(),
                full: request.full,
                items_total: total,
                items_indexed: indexed,
                items_skipped: skipped,
                duration_ms,
                embedding_model: self.embedder.model_id().to_string(),
                embedding_dim: self.embedder.dim(),
            })
        });
        match outcome {
            Ok(outcome) => Ok(outcome),
            Err(error) => {
                let duration_ms = self.elapsed_ms(started);
                let mut metadata = Map::new();
                metadata.insert("duration_ms".into(), json!(duration_ms));
                let _ = self.write_txn(|txn| {
                    txn.execute(
                        "INSERT INTO vector_index_operations( \
                           id, operation, status, requested_at, started_at, completed_at, \
                           error_message, metadata_json) \
                         VALUES (?, ?, 'failed', ?, ?, ?, ?, ?) \
                         ON CONFLICT(id) DO UPDATE SET \
                           status='failed', \
                           completed_at=excluded.completed_at, \
                           error_message=excluded.error_message, \
                           metadata_json=excluded.metadata_json",
                        rusqlite::params![
                            op_id,
                            operation,
                            requested_at,
                            requested_at,
                            self.clock.now_iso(),
                            error.to_string(),
                            json_of(&metadata),
                        ],
                    )?;
                    Ok(())
                });
                Err(error)
            }
        }
    }

    fn vector_text_hashes(
        &self,
        conn: &rusqlite::Connection,
    ) -> Result<HashMap<String, String>, CoreError> {
        let mut statement = conn.prepare(
            "SELECT item_id, text_hash FROM vector_embeddings \
             WHERE embedding_model=? AND embedding_dim=?",
        )?;
        let rows = statement.query_map(
            rusqlite::params![self.embedder.model_id(), self.embedder.dim() as i64],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        Ok(rows.collect::<Result<HashMap<_, _>, _>>()?)
    }

    fn iter_vector_source_items(
        &self,
        conn: &rusqlite::Connection,
        include_nodes: bool,
        include_chunks: bool,
    ) -> Result<Vec<VectorItem>, CoreError> {
        let mut items: Vec<VectorItem> = Vec::new();
        if include_nodes {
            let mut statement = conn.prepare(
                "SELECT id, type, title, summary, metadata_json FROM nodes \
                 WHERE type <> 'Chunk' ORDER BY updated_at DESC, id ASC",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            })?;
            for row in rows {
                let (id, node_type, title, summary, metadata_json) = row?;
                let metadata = safe_loads(Some(&metadata_json));
                let text =
                    vector_text_for_node(&title, summary.as_deref().unwrap_or(""), &metadata);
                if text.is_empty() {
                    continue;
                }
                let mut item_metadata = Map::new();
                item_metadata.insert("node_type".into(), json!(node_type));
                for (key, value) in &metadata {
                    item_metadata.insert(key.clone(), value.clone());
                }
                items.push(VectorItem {
                    item_id: id.clone(),
                    item_type: "node".into(),
                    source_node: id,
                    text,
                    metadata: item_metadata,
                });
            }
        }
        if include_chunks {
            let mut statement = conn.prepare(
                "SELECT c.id, c.source_node AS parent_source_node, c.text, c.metadata_json \
                 FROM chunks c JOIN nodes n ON n.id=c.id \
                 ORDER BY c.created_at DESC, c.id ASC",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            for row in rows {
                let (chunk_id, parent, chunk_text, metadata_json) = row?;
                let text = clean_text(&super::chunk_parents::chunk_index_text_json(
                    chunk_text.as_deref().unwrap_or(""),
                    Some(&metadata_json),
                ));
                if text.is_empty() {
                    continue;
                }
                let mut metadata = safe_loads(Some(&metadata_json));
                metadata.insert("parent_source_node".into(), json!(parent));
                items.push(VectorItem {
                    item_id: chunk_id.clone(),
                    item_type: "chunk".into(),
                    source_node: chunk_id,
                    text,
                    metadata,
                });
            }
        }
        Ok(items)
    }

    fn elapsed_ms(&self, started: f64) -> f64 {
        round_to((self.clock.perf_counter() - started) * 1000.0, 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_base::store::Store;
    use std::sync::Arc;

    fn item(id: &str) -> VectorItem {
        VectorItem {
            item_id: id.into(),
            item_type: "chunk".into(),
            source_node: "document".into(),
            text: "passage".into(),
            metadata: Map::new(),
        }
    }

    #[test]
    fn supplied_vector_lookup_borrows_and_keeps_the_first_matching_value() {
        let dir = tempfile::tempdir().unwrap();
        let writer = GraphWriter::open(
            Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap()),
            dir.path().join("blobs"),
        )
        .unwrap();
        let mut copies = 0;
        for size in [1000usize, 10000] {
            let items: Vec<_> = (0..size).map(|i| item(&i.to_string())).collect();
            let mut supplied: Vec<_> = items
                .iter()
                .enumerate()
                .map(|(i, it)| {
                    (
                        it.item_id.clone(),
                        SuppliedVector {
                            values: vec![i as f64; 16],
                            ..Default::default()
                        },
                    )
                })
                .collect();
            supplied.push((
                "0".into(),
                SuppliedVector {
                    values: vec![-1.0; 16],
                    ..Default::default()
                },
            ));
            let start = std::time::Instant::now();
            let prepared = writer.prepare_vectors(items, &supplied, true);
            eprintln!("lookup {size} {:?}", start.elapsed());
            assert_eq!(prepared.len(), size);
            for (i, entry) in prepared.iter().enumerate() {
                let vector = entry.supplied.as_ref().unwrap();
                assert_eq!(vector.values[0], i as f64);
                if vector.values.as_ptr() != supplied[i].1.values.as_ptr() {
                    copies += 1;
                }
            }
        }
        assert_eq!(copies, 0);
        let supplied = vec![
            ("x".into(), SuppliedVector::default()),
            (
                "x".into(),
                SuppliedVector {
                    values: vec![1.0],
                    ..Default::default()
                },
            ),
            (
                "x".into(),
                SuppliedVector {
                    values: vec![2.0],
                    ..Default::default()
                },
            ),
        ];
        for native in [true, false] {
            let prepared = writer.prepare_vectors(vec![item("x"), item("y")], &supplied, native);
            let first = if native { 0 } else { 1 };
            assert!(std::ptr::eq(
                prepared[0].supplied.unwrap(),
                &supplied[first].1
            ));
            assert!(prepared[1].supplied.is_none());
            assert_eq!(prepared[1].precomputed_native.is_some(), native);
        }
    }
}
