use lattice_egress::embed_http::Embedder;
use lattice_egress::text_models::{TextModels, TextPurpose};
use lattice_graph_store::graph_write::{Clock, GraphWriter, SystemClock};
use lattice_store_api::graph::SuppliedVector;

use super::status;

pub(crate) async fn drain_once(
    graph: GraphWriter,
    db: std::path::PathBuf,
    limit: usize,
    models: TextModels,
) -> Result<crate::jobs::tick::DrainOutcome, String> {
    if !models.has_embedder().await {
        return tokio::task::spawn_blocking(move || drain_queue(&graph, &db, limit))
            .await
            .map_err(|error| error.to_string());
    }
    let semantic_upgrade = !matches!(Embedder::from_env(), Some(Ok(Embedder::Hash(_))));
    let claimed = {
        let graph = graph.clone();
        tokio::task::spawn_blocking(move || {
            if semantic_upgrade {
                let upgraded = graph
                    .write_txn(|txn| Ok(enqueue_on(txn, limit.saturating_mul(2).max(32))))
                    .map_err(|e| e.to_string())?;
                if upgraded > 0 {
                    tracing::info!("enqueued {upgraded} semantic upgrade job(s)");
                }
            }
            claim_on_writer(&graph, limit)
        })
        .await
        .map_err(|error| error.to_string())??
    };
    if claimed.is_empty() {
        return Ok(crate::jobs::tick::DrainOutcome::default());
    }
    let items = {
        let db = db.clone();
        let claimed = claimed.clone();
        tokio::task::spawn_blocking(move || embed_items_for_nodes(&db, &claimed))
            .await
            .map_err(|error| error.to_string())?
    };
    let supplied = match embed_texts_batched(&models, &items).await {
        Ok(supplied) => supplied,
        Err(error) => {
            let graph = graph.clone();
            let claimed = claimed.clone();
            match tokio::task::spawn_blocking(move || release_claim(&graph, &claimed)).await {
                Ok(Ok(())) => {}
                Ok(Err(rel_err)) => {
                    tracing::warn!("failed to release vector job claim: {rel_err}");
                }
                Err(join_err) => {
                    tracing::warn!("release_claim task panicked/cancelled: {join_err}");
                }
            }
            return Err(error);
        }
    };
    tokio::task::spawn_blocking(move || drain_claimed(&graph, &db, &claimed, &supplied))
        .await
        .map_err(|error| error.to_string())
}

async fn embed_texts_batched(
    models: &TextModels,
    items: &[(String, String, String)],
) -> Result<Vec<(String, SuppliedVector)>, String> {
    use crate::jobs::drain::{embed_batches, embed_inflight, EMBED_BATCH};

    if items.is_empty() {
        return Ok(Vec::new());
    }
    let batches = embed_batches(items, EMBED_BATCH);
    let width = embed_inflight(batches.len());
    let mut supplied = Vec::with_capacity(items.len());
    for wave in batches.chunks(width) {
        let mut set = tokio::task::JoinSet::new();
        for batch in wave {
            let models = models.clone();
            let texts: Vec<String> = batch.iter().map(|item| item.2.clone()).collect();
            let ids: Vec<String> = batch.iter().map(|item| item.1.clone()).collect();
            set.spawn(async move {
                let embedded = models
                    .embed_items(&ids, &texts, TextPurpose::Passage)
                    .await
                    .map_err(|error| error.to_string());
                (ids, embedded)
            });
        }
        while let Some(joined) = set.join_next().await {
            let (ids, embedded) = joined.map_err(|error| error.to_string())?;
            let embedded = embedded?;
            let model_id = embedded.model_id().to_string();
            let dim = embedded.dimension();
            for (item_id, values) in ids.into_iter().zip(embedded.vectors) {
                if values.is_empty() {
                    continue;
                }
                supplied.push((
                    item_id,
                    SuppliedVector {
                        values,
                        model_id: model_id.clone(),
                        dim,
                    },
                ));
            }
        }
    }
    Ok(supplied)
}

fn release_claim(graph: &GraphWriter, ids: &[String]) -> Result<(), String> {
    graph
        .write_txn(|txn| {
            for id in ids {
                txn.execute(
                    "UPDATE vector_jobs SET status='pending' WHERE node_id=?1 AND status='running'",
                    [id],
                )?;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())
}

const QUEUE: &str = "CREATE TABLE IF NOT EXISTS vector_jobs (
    node_id TEXT PRIMARY KEY,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    detail TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
)";

fn enqueue_on(conn: &rusqlite::Connection, batch_cap: usize) -> usize {
    let raw_contract: Option<String> = conn
        .query_row(
            "SELECT value FROM graph_meta WHERE key='embedding_index_contract'",
            [],
            |row| row.get(0),
        )
        .ok();
    let Some(contract) = raw_contract.and_then(|s| {
        serde_json::from_str::<lattice_base::inference::embedding_contract::EmbeddingIndexContract>(
            &s,
        )
        .ok()
    }) else {
        return 0;
    };
    if !contract.is_semantic() {
        return 0;
    }
    let target_model = contract.model_id.trim();
    if target_model.is_empty() {
        return 0;
    }
    if conn.execute_batch(QUEUE).is_err() {
        return 0;
    }
    let sql = "SELECT DISTINCT COALESCE(NULLIF(ve.source_node, ''), ve.item_id) AS nid
        FROM vector_embeddings ve
        JOIN nodes n ON n.id = COALESCE(NULLIF(ve.source_node, ''), ve.item_id)
        LEFT JOIN vector_jobs vj ON vj.node_id = n.id
        WHERE COALESCE(ve.embedding_model, '') != ?1
          AND (vj.node_id IS NULL OR vj.status = 'done')
        LIMIT ?2";
    let Ok(mut stmt) = conn.prepare(sql) else {
        return 0;
    };
    let candidates: Vec<String> = stmt
        .query_map(rusqlite::params![target_model, batch_cap as i64], |r| {
            r.get(0)
        })
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .collect();
    if candidates.is_empty() {
        return 0;
    }
    let now = SystemClock.now_iso();
    let mut enqueued = 0usize;
    for node_id in candidates {
        let changed = conn
            .execute(
                "INSERT INTO vector_jobs(node_id, status, attempts, detail, created_at, updated_at)
                 VALUES (?1, 'pending', 0, 'semantic_upgrade', ?2, ?2)
                 ON CONFLICT(node_id) DO UPDATE SET
                   status='pending',
                   detail='semantic_upgrade',
                   updated_at=excluded.updated_at
                 WHERE vector_jobs.status = 'done'",
                rusqlite::params![node_id, now],
            )
            .unwrap_or(0);
        enqueued += changed;
    }
    enqueued
}

pub fn drain_queue(
    graph: &GraphWriter,
    db: &std::path::Path,
    limit: usize,
) -> crate::jobs::tick::DrainOutcome {
    match claim_on_writer(graph, limit) {
        Ok(ids) => drain_claimed(graph, db, &ids, &[]),
        Err(detail) => crate::jobs::tick::DrainOutcome {
            detail: Some(detail),
            ..Default::default()
        },
    }
}

pub fn claim_pending(db: &std::path::Path, limit: usize) -> Vec<String> {
    if !db.is_file() || limit == 0 {
        return Vec::new();
    }
    let writer = lattice_base::store::Store::open(db).and_then(|store| {
        GraphWriter::open(
            std::sync::Arc::new(store),
            db.with_file_name("knowledge_graph_blobs"),
        )
    });
    writer
        .map_err(|e| e.to_string())
        .and_then(|graph| claim_on_writer(&graph, limit))
        .unwrap_or_default()
}

fn claim_on_writer(graph: &GraphWriter, limit: usize) -> Result<Vec<String>, String> {
    graph
        .write_txn(|txn| Ok(claim_pending_on(txn, limit)?))
        .map_err(|e| e.to_string())
}

fn claim_pending_on(
    txn: &rusqlite::Transaction<'_>,
    limit: usize,
) -> rusqlite::Result<Vec<String>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    recover_stale_running(txn);
    let now = SystemClock.now_iso();

    let sql_ordered = "UPDATE vector_jobs SET status='running', updated_at=?1 \
         WHERE node_id IN (\
            SELECT node_id FROM vector_jobs WHERE status='pending' \
            ORDER BY created_at ASC, node_id ASC LIMIT ?2\
         ) RETURNING node_id";
    let sql_plain = "UPDATE vector_jobs SET status='running', updated_at=?1 \
         WHERE node_id IN (\
            SELECT node_id FROM vector_jobs WHERE status='pending' LIMIT ?2\
         ) RETURNING node_id";
    let ids = match collect_returning(txn, sql_ordered, &now, limit) {
        Ok(ids) => ids,
        Err(_) => collect_returning(txn, sql_plain, &now, limit)?,
    };

    Ok(ids)
}

fn collect_returning(
    txn: &rusqlite::Transaction<'_>,
    sql: &str,
    now: &str,
    limit: usize,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut statement = txn.prepare(sql)?;
    let rows = statement.query_map(rusqlite::params![now, limit as i64], |row| row.get(0))?;
    Ok(rows.filter_map(Result::ok).collect())
}

fn recover_stale_running(conn: &rusqlite::Connection) {
    // WHY: a new store gets this table with its first job.
    if conn.prepare("SELECT 1 FROM vector_jobs LIMIT 0").is_err() {
        return;
    }
    let clock = SystemClock;
    let cutoff_unix = (clock.unix_time() as i64)
        .saturating_sub(crate::jobs::drain::STALE_RUNNING_SECS as i64)
        .max(0) as u64;
    let now = clock.now_iso();
    let cutoff = stale_iso_cutoff(&now, cutoff_unix, clock.unix_time() as u64);
    let recovered = conn.execute(
        "UPDATE vector_jobs SET status='pending' \
         WHERE status='running' AND updated_at < ?1",
        [&cutoff],
    );
    if let Err(error) = recovered {
        tracing::error!(%error, "stopped vector jobs could not be put back in the queue");
    }
}

fn stale_iso_cutoff(now_iso: &str, cutoff_unix: u64, now_unix: u64) -> String {
    if now_iso.len() < 19 || now_unix < cutoff_unix {
        return now_iso.to_string();
    }
    let delta = now_unix.saturating_sub(cutoff_unix);
    shift_iso_seconds(now_iso, -(delta as i64)).unwrap_or_else(|| now_iso.to_string())
}

fn shift_iso_seconds(stamp: &str, delta: i64) -> Option<String> {
    if stamp.len() < 19 || !stamp.is_char_boundary(10) || stamp.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    let date = &stamp[..10];
    let hour: i64 = stamp.get(11..13)?.parse().ok()?;
    let minute: i64 = stamp.get(14..16)?.parse().ok()?;
    let second: i64 = stamp.get(17..19)?.parse().ok()?;
    let tod = hour * 3600 + minute * 60 + second + delta;
    if (0..86_400).contains(&tod) {
        return Some(format!(
            "{date}T{:02}:{:02}:{:02}",
            tod / 3600,
            (tod % 3600) / 60,
            tod % 60
        ));
    }
    if tod < 0 {
        return Some(format!("{date}T00:00:00"));
    }
    Some(format!("{date}T23:59:59"))
}

pub fn drain_claimed(
    graph: &GraphWriter,
    db: &std::path::Path,
    ids: &[String],
    supplied: &[(String, SuppliedVector)],
) -> crate::jobs::tick::DrainOutcome {
    let mut outcome = crate::jobs::tick::DrainOutcome::default();
    if graph.store().path() != db {
        outcome.detail = Some("graph database mismatch".into());
        return outcome;
    }
    outcome.claimed = ids.len() as u64;
    for node_id in ids {
        let result = if supplied.is_empty() {
            graph.write_vectors(node_id)
        } else {
            graph.write_vectors_with(node_id, supplied)
        };
        let status = if result.status == "indexed" || result.status == "noop" {
            outcome.indexed += 1;
            "done"
        } else {
            outcome.retried += 1;
            "pending"
        };
        if let Err(e) = graph.write_txn(|txn| {
            txn.execute(
                "UPDATE vector_jobs SET status=?1 WHERE node_id=?2",
                [status, node_id.as_str()],
            )?;
            Ok(())
        }) {
            outcome.detail = Some(e.to_string());
        }
    }
    outcome
}

pub fn embed_items_for_nodes(
    db: &std::path::Path,
    node_ids: &[String],
) -> Vec<(String, String, String)> {
    let Ok(conn) = lattice_base::store::open_read_only(db) else {
        return Vec::new();
    };
    embed_items_on(&conn, node_ids)
}

fn embed_items_on(
    conn: &rusqlite::Connection,
    node_ids: &[String],
) -> Vec<(String, String, String)> {
    let mut items = Vec::new();
    for node_id in node_ids {
        if let Ok((id, node_type, title, summary, metadata_json)) = conn.query_row(
            "SELECT id, type, title, summary, metadata_json FROM nodes WHERE id=?",
            [node_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        ) {
            if node_type != "Chunk" {
                let metadata = lattice_base::pytext::safe_loads(Some(&metadata_json));
                let text = status::vector_text_for_node(
                    &title,
                    summary.as_deref().unwrap_or(""),
                    &metadata,
                );
                if !text.is_empty() {
                    items.push((id.clone(), id.clone(), text));
                }
            }
        }
        if let Ok(mut statement) = conn.prepare(
            "SELECT c.id, c.text, c.metadata_json FROM chunks c WHERE c.source_node=? \
             ORDER BY c.created_at ASC, c.id ASC",
        ) {
            if let Ok(rows) = statement.query_map([node_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    let text = lattice_base::pytext::clean_text(
                        &lattice_graph_store::graph_write::chunk_parents::chunk_index_text_json(
                            row.1.as_deref().unwrap_or(""),
                            row.2.as_deref(),
                        ),
                    );
                    if !text.is_empty() {
                        items.push((node_id.clone(), row.0, text));
                    }
                }
            }
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_claims_on_the_same_store_never_share_a_node() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("knowledge_graph.sqlite");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE vector_jobs (
               node_id TEXT PRIMARY KEY,
               status TEXT NOT NULL DEFAULT 'pending',
               attempts INTEGER NOT NULL DEFAULT 0,
               detail TEXT,
               created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL
             );",
        )
        .unwrap();
        for index in 0..10 {
            conn.execute(
                "INSERT INTO vector_jobs(node_id, status, created_at, updated_at) \
                 VALUES (?1, 'pending', '2026-08-01T00:00:00', '2026-08-01T00:00:00')",
                [format!("n{index:02}")],
            )
            .unwrap();
        }
        drop(conn);

        let first = claim_pending(&db, 6);
        let second = claim_pending(&db, 6);
        assert_eq!(first.len(), 6);
        assert_eq!(second.len(), 4);
        let mut all = first;
        all.extend(second);
        all.sort();
        let before = all.len();
        all.dedup();
        assert_eq!(all.len(), before, "a node was claimed twice");
        assert_eq!(all.len(), 10);
    }

    #[test]
    fn the_stale_cutoff_rewinds_two_minutes_on_the_same_day() {
        assert_eq!(
            shift_iso_seconds("2026-08-17T12:00:00", -120).as_deref(),
            Some("2026-08-17T11:58:00")
        );
        assert_eq!(
            shift_iso_seconds("2026-08-17T00:00:30", -120).as_deref(),
            Some("2026-08-17T00:00:00")
        );
    }

    #[test]
    fn semantic_contract_enqueues_hash_fallback_nodes_for_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("knowledge_graph.sqlite");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE graph_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE nodes(id TEXT PRIMARY KEY, type TEXT, title TEXT, summary TEXT, metadata_json TEXT);
             CREATE TABLE vector_embeddings(item_id TEXT PRIMARY KEY, item_type TEXT, source_node TEXT,
               embedding BLOB, embedding_dim INT, embedding_model TEXT, text_hash TEXT, metadata_json TEXT, indexed_at TEXT);
             CREATE TABLE vector_jobs(node_id TEXT PRIMARY KEY, status TEXT NOT NULL DEFAULT 'pending',
               attempts INTEGER NOT NULL DEFAULT 0, detail TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO nodes VALUES ('n1', 'Note', 'Alpha', 'body', '{}');
             INSERT INTO nodes VALUES ('n2', 'Note', 'Beta', 'body', '{}');
             INSERT INTO vector_embeddings VALUES ('n1','node','n1',x'00',384,'lattice-local-hash-v1','h1','{}','2026-11-17T00:00:00');
             INSERT INTO vector_embeddings VALUES ('n2','node','n2',x'00',768,'huggingface:google/embeddinggemma-2:768','h2','{}','2026-11-17T00:00:00');
             INSERT INTO vector_jobs VALUES ('n1', 'done', 0, NULL, '2026-11-17T00:00:00', '2026-11-17T00:00:00');",
        )
        .unwrap();
        assert_eq!(enqueue_on(&conn, 16), 0);

        let semantic =
            lattice_base::inference::embedding_contract::EmbeddingIndexContract::from_semantic(
                "huggingface",
                "huggingface:google/embeddinggemma-2:768",
                768,
            );
        conn.execute(
            "INSERT INTO graph_meta(key, value) VALUES ('embedding_index_contract', ?1)",
            [serde_json::to_string(&semantic).unwrap()],
        )
        .unwrap();
        assert_eq!(enqueue_on(&conn, 16), 1);
        assert_eq!(enqueue_on(&conn, 16), 0);
        assert_eq!(
            claim_pending_on(&conn.unchecked_transaction().unwrap(), 10).unwrap(),
            vec!["n1".to_string()]
        );
    }
}
