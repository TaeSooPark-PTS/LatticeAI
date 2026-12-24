//! Chunks that are stored but not embedded yet.
//!
//! A chunk ingested a moment ago has no vector until the indexer reaches it. The newest few are
//! embedded for the query that is asking, so that it can match them by meaning at once. Any
//! others stay reachable through the keyword channel, which reads the text itself.

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use lattice_base::pytext::truncate_chars;
use lattice_base::store::CoreError;
use lattice_egress::text_models::{TextModels, TextPurpose};
use rusqlite::Connection;

use crate::bm25::QueryVectorOverride;
use crate::service::Scope;
use crate::vector_alignment::unembedded_chunks;

/// The most chunks one query embeds.
pub const FRESH_CHUNKS: usize = 8;
const EMBED_CHARS: usize = 8_000;
const EMBED_TIMEOUT: Duration = Duration::from_millis(400);
const REMEMBERED: usize = 64;

/// A stored chunk with a vector that was computed for the current query only.
#[derive(Debug, Clone, PartialEq)]
pub struct FreshVector {
    pub item_id: String,
    pub vector: Vec<f64>,
}

/// Ids and texts of the newest chunks without a vector that a search of this scope may show.
pub fn pending_chunks(
    conn: &Connection,
    scope: &Scope,
) -> Result<Vec<(String, String)>, CoreError> {
    let rows = unembedded_chunks(conn, Some(scope), false)?;
    Ok(rows
        .into_iter()
        .take(FRESH_CHUNKS)
        .filter_map(|row| Some((row.item_id, truncate_chars(&row.chunk_text?, EMBED_CHARS))))
        .collect())
}

type Remembered = VecDeque<((String, String), Vec<f64>)>;

static RECENT_VECTORS: Mutex<Remembered> = Mutex::new(VecDeque::new());

fn recall(model_id: &str, text: &str) -> Option<Vec<f64>> {
    RECENT_VECTORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|((model, known), _)| model == model_id && known == text)
        .map(|(_, vector)| vector.clone())
}

fn remember(model_id: &str, text: String, vector: Vec<f64>) {
    let mut recent = RECENT_VECTORS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    recent.push_back(((model_id.to_string(), text), vector));
    while recent.len() > REMEMBERED {
        recent.pop_front();
    }
}

/// Embeds the newest chunks the indexer has not reached, with the model that embedded the query.
///
/// Leaves the query untouched when there are none or the model does not answer in time.
pub async fn embed_fresh_chunks(
    models: &TextModels,
    pending: Vec<(String, String)>,
    query: &mut QueryVectorOverride,
) {
    let mut unknown: Vec<(String, String)> = Vec::new();
    for (item_id, text) in pending {
        match recall(&query.model_id, &text) {
            Some(vector) => query.fresh.push(FreshVector { item_id, vector }),
            None => unknown.push((item_id, text)),
        }
    }
    if unknown.is_empty() {
        return;
    }
    let texts: Vec<String> = unknown.iter().map(|(_, text)| text.clone()).collect();
    let embedding = models.embed(&texts, TextPurpose::Passage);
    let Ok(Ok(batch)) = tokio::time::timeout(EMBED_TIMEOUT, embedding).await else {
        return;
    };
    if batch.model_id() != query.model_id || batch.dimension() != query.vector.len() {
        return;
    }
    for ((item_id, text), vector) in unknown.into_iter().zip(batch.vectors) {
        remember(&query.model_id, text, vector.clone());
        query.fresh.push(FreshVector { item_id, vector });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_base::store::Store;
    use lattice_knowledge::graph_write::types::NodeSpec;
    use lattice_knowledge::graph_write::GraphWriter;
    use std::sync::Arc;

    fn store(dir: &tempfile::TempDir) -> GraphWriter {
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
        let writer = GraphWriter::open(store, dir.path().join("blobs")).unwrap();
        for (id, workspace, owner) in [
            ("d1", "w1", None),
            ("d2", "w2", None),
            ("d3", "w1", Some("ann@x.io")),
        ] {
            let node = NodeSpec {
                id: id.into(),
                node_type: "Document".into(),
                title: id.into(),
                workspace_id: Some(workspace.into()),
                ..NodeSpec::default()
            };
            writer.upsert_nodes(&[node]).unwrap();
            writer
                .write_txn(|conn| {
                    conn.execute(
                        "UPDATE nodes_v2 SET owner_id = ?2, visibility = CASE WHEN ?2 IS NULL THEN visibility ELSE 'private' END WHERE id = ?1",
                        rusqlite::params![id, owner],
                    )?;
                    Ok(())
                })
                .unwrap();
        }
        writer
            .write_txn(|conn| {
                for n in 0..12 {
                    conn.execute(
                        "INSERT INTO chunks VALUES (?1, 'd1', ?1, '{}', '2026')",
                        [format!("c{n:02}")],
                    )?;
                }
                conn.execute_batch(
                    "INSERT INTO vector_embeddings VALUES
                       ('c11','chunk','d1','h',x'00',1,'m','{}','2026');
                     INSERT INTO chunks VALUES
                       ('other','d2','x','{}','2026'), ('private','d3','y','{}','2026');",
                )?;
                Ok(())
            })
            .unwrap();
        writer
    }

    fn ids(writer: &GraphWriter, scope: &Scope) -> Vec<String> {
        writer
            .store()
            .with_read_conn(|conn| pending_chunks(conn, scope))
            .unwrap()
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    #[test]
    fn only_the_newest_unembedded_chunks_a_reader_may_see_are_pending() {
        let dir = tempfile::tempdir().unwrap();
        let writer = store(&dir);
        let everything = ids(&writer, &Scope::default());
        assert_eq!(everything.len(), FRESH_CHUNKS);
        assert_eq!(everything[..3], ["private", "other", "c10"]);
        assert_eq!(ids(&writer, &Scope::for_workspace("w2")), ["other"]);
        for (viewer, first) in [("ann@x.io", "private"), ("bob@x.io", "c10")] {
            let scope = Scope {
                allowed_workspaces: lattice_knowledge::workspace_scope(Some("w1"), Some(viewer)),
                include_legacy_global: false,
            };
            assert_eq!(ids(&writer, &scope)[0], first, "{viewer}");
        }
    }

    #[test]
    fn a_search_shows_fresh_chunks_only_to_readers_of_their_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let writer = store(&dir);
        let model = lattice_base::embeddings::LocalEmbeddingModel::new(384);
        writer
            .write_txn(|conn| {
                conn.execute_batch(
                    "INSERT INTO chunks VALUES
                       ('mine','d1','orbital drift report','{}','2026'),
                       ('theirs','d2','orbital drift report','{}','2026');",
                )?;
                conn.execute(
                    "UPDATE vector_embeddings SET embedding = ?1, embedding_dim = 384, embedding_model = ?2",
                    rusqlite::params![model.encode(&model.embed("unrelated")), model.model_id()],
                )?;
                Ok(())
            })
            .unwrap();
        let found = writer
            .store()
            .with_read_conn(|conn| {
                crate::service::vector_search(
                    conn,
                    &model,
                    "orbital drift report",
                    5,
                    0.5,
                    &Scope::for_workspace("w1"),
                    false,
                )
            })
            .unwrap();
        let hits: Vec<&str> = found["matches"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|hit| hit["id"].as_str())
            .collect();
        assert_eq!(hits, ["mine"], "{found}");
        assert_eq!(found["freshness"]["fresh_chunks"], 8, "{found}");
        assert_eq!(found["freshness"]["pending_chunks"], 5, "{found}");

        let hybrid = writer
            .store()
            .with_read_conn(|conn| {
                let ranking = crate::temporal::TemporalRanking::from_env()
                    .with_scope(Scope::for_workspace("w1"));
                crate::temporal::ranked_search(
                    conn,
                    "orbital drift report",
                    0.0,
                    &ranking,
                    5,
                    false,
                    |call| {
                        let options = crate::service_hybrid::ServiceHybridOptions {
                            scope: Scope::for_workspace("w1"),
                            ..Default::default()
                        };
                        crate::service_hybrid::service_hybrid_search(
                            conn,
                            &model,
                            &call.search_query,
                            &options,
                        )
                    },
                )
            })
            .unwrap();
        let text = hybrid.to_string();
        assert!(text.contains("\"mine\""), "{text}");
        assert!(!text.contains("theirs"), "{text}");
    }

    #[test]
    fn remembered_vectors_are_bounded_and_keyed_by_model() {
        for n in 0..REMEMBERED + 4 {
            remember("bounded", format!("t{n}"), vec![n as f64]);
        }
        assert!(recall("bounded", "t0").is_none());
        let last = format!("t{}", REMEMBERED + 3);
        assert_eq!(
            recall("bounded", &last),
            Some(vec![(REMEMBERED + 3) as f64])
        );
        assert!(recall("another", &last).is_none());
    }
}
