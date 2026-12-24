//! Reads the vector index behind a [`ReadFence`], without ever syncing a large index inline.
//!
//! A reader first captures the store position it must not be served from before. An index that
//! applied it answers directly. One that lags answers from what it has plus the rows it is
//! missing, scored from the store, while a background catch-up brings it forward.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use lattice_graph_store::{read_outbox, EMBEDDINGS_TABLE};
use lattice_store_api::epoch::{GraphEpoch, ReadFence};
use rusqlite::Connection;

use super::cache::{Entry, GraphKey};
use super::simd::{dot, normalize};
use super::{
    bump, cache, catch_up, decode_f32_blob, native_disabled, open_cached, query_native_hnsw,
    refresh, state_token, stored_rows, watermark_with_tail, CachedGraph, NativeHnswGraph, Refresh,
    CACHE_MISSES, INLINE_SYNC_ROWS,
};

/// How long a reader waits for the index before it goes without.
pub const FENCE_WAIT: Duration = Duration::from_millis(30);
/// The most lagging rows a reader scores itself.
pub const MERGE_ROWS: usize = 512;
const OUTBOX_SCAN: usize = 1_024;
const ATTEMPTS: usize = 2;

/// How the index stood towards the fence of one read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceState {
    /// The index had applied everything the reader may expect.
    Current,
    /// The reader scored this many rows the index did not have yet, and missed none.
    Merged { rows: usize },
    /// More rows were missing than one reader scores. Only the newest were considered.
    Pending { scored: usize },
}

impl FenceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Merged { .. } => "merged",
            Self::Pending { .. } => "pending",
        }
    }
}

/// Nearest stored items, best first, and what they were read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FencedCandidates {
    pub ids: Vec<String>,
    pub index_size: usize,
    pub state: FenceState,
}

impl FencedCandidates {
    fn current((ids, index_size): (Vec<String>, usize)) -> Self {
        Self {
            ids,
            index_size,
            state: FenceState::Current,
        }
    }
}

struct MissingRow {
    item_id: String,
    vector: Vec<f32>,
}

/// Returns up to `k` stored items nearest to `query` that are at least as fresh as this call.
///
/// `scope` is the one workspace the reader sees, or `*`. An error means the index cannot serve
/// this read and the caller has to scan the store.
pub fn query_fenced(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    query: &[f64],
    k: usize,
    scope: &str,
) -> Result<FencedCandidates, String> {
    if native_disabled() {
        return Err("LATTICEAI_NATIVE_HNSW disables native HNSW".into());
    }
    let path = conn
        .path()
        .filter(|path| !path.is_empty() && conn.is_autocommit());
    let fence =
        lattice_graph_store::capture_fence(conn, scope).map_err(|error| error.to_string())?;
    let (Some(path), Some(fence)) = (path, fence) else {
        return query_native_hnsw(conn, model_id, dim, query, k).map(FencedCandidates::current);
    };
    let key: GraphKey = (Path::new(path).to_path_buf(), model_id.to_owned(), dim);
    let checkout = cache().checkout(&key);
    if checkout.miss {
        bump(&CACHE_MISSES);
    }
    let entry = checkout.entry;
    entry.touch();
    for _ in 0..ATTEMPTS {
        let Some(slot) = entry.read_within(FENCE_WAIT) else {
            break;
        };
        if let Some((cached, applied)) = slot
            .as_ref()
            .and_then(|cached| Some((cached, cached.applied?)))
            .filter(|(_, applied)| applied.lineage == fence.lineage)
        {
            if let Some(reached) = reaches(conn, applied, &fence)? {
                let hits = (cached.graph.query(query, k), cached.graph.active_len());
                drop(slot);
                if reached.seq > applied.seq {
                    advance(&entry, applied, reached);
                }
                return Ok(FencedCandidates::current(hits));
            }
            if !syncs_inline(conn, model_id, dim, cached)? {
                let answer = merged(conn, model_id, dim, cached, (query, k))?;
                drop(slot);
                catch_up::start(key, entry);
                return Ok(answer);
            }
        }
        drop(slot);
        if let Some(answer) = open_or_sync(conn, &key, &entry, &fence, (query, k))? {
            return Ok(answer);
        }
    }
    Err("the vector index is busy".into())
}

/// Opens the graph of a store that has none yet and syncs a small one. `None` means read again.
fn open_or_sync(
    conn: &Connection,
    key: &GraphKey,
    entry: &Arc<Entry>,
    fence: &ReadFence,
    (query, k): (&[f64], usize),
) -> Result<Option<FencedCandidates>, String> {
    let (path, model_id, dim) = key;
    let Some(mut slot) = entry.write_within(FENCE_WAIT) else {
        return Err("the vector index is busy".into());
    };
    if slot
        .as_ref()
        .and_then(|cached| cached.applied)
        .is_some_and(|applied| applied.lineage != fence.lineage)
    {
        *slot = None;
    }
    if slot.is_none() {
        *slot = Some(open_cached(path, model_id, *dim)?);
    }
    let Some(cached) = slot.as_mut() else {
        return Ok(None);
    };
    if syncs_inline(conn, model_id, *dim, cached)? {
        if refresh(path, model_id, *dim, cached)? != Refresh::Unchanged {
            entry
                .bytes
                .store(cached.graph.heap_bytes(), Ordering::Relaxed);
        }
        let hits = (cached.graph.query(query, k), cached.graph.active_len());
        return Ok(Some(FencedCandidates::current(hits)));
    }
    let building = cached.applied.is_none();
    drop(slot);
    if building {
        catch_up::start(key.clone(), Arc::clone(entry));
        return Err("the vector index is being built in the background".into());
    }
    Ok(None)
}

fn merged(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    cached: &CachedGraph,
    (query, k): (&[f64], usize),
) -> Result<FencedCandidates, String> {
    let (missing, complete) = missing_rows(conn, model_id, dim, cached)?;
    let rows = missing.len();
    Ok(FencedCandidates {
        ids: merge(&cached.graph, &missing, query, k),
        index_size: cached.graph.active_len(),
        state: if complete {
            FenceState::Merged { rows }
        } else {
            FenceState::Pending { scored: rows }
        },
    })
}

/// Notes how far the commit log was followed, unless someone else is using the graph.
fn advance(entry: &Entry, from: GraphEpoch, reached: GraphEpoch) {
    if let Ok(mut slot) = entry.graph.try_write() {
        if let Some(cached) = slot.as_mut().filter(|cached| cached.applied == Some(from)) {
            cached.applied = Some(reached);
        }
    }
}

/// How far a graph at `applied` stands once the commits that cannot concern it are skipped.
///
/// `None` means a commit the fence protects may be missing.
fn reaches(
    conn: &Connection,
    applied: GraphEpoch,
    fence: &ReadFence,
) -> Result<Option<GraphEpoch>, String> {
    if fence.is_satisfied_by(&applied) {
        return Ok(Some(applied));
    }
    let commits = read_outbox(conn, applied.seq, OUTBOX_SCAN).map_err(|error| error.to_string())?;
    let unbroken = (applied.seq + 1..)
        .zip(&commits)
        .all(|(expected, commit)| commit.seq == expected);
    let Some(last) = commits.last().filter(|_| unbroken) else {
        return Ok(None);
    };
    if last.seq < fence.min_seq {
        return Ok(None);
    }
    let mut embeddings = commits
        .iter()
        .flat_map(|commit| &commit.effects)
        .filter(|touch| touch.kind == EMBEDDINGS_TABLE)
        .peekable();
    if embeddings.peek().is_none() {
        return Ok(Some(GraphEpoch {
            lineage: applied.lineage,
            seq: last.seq,
        }));
    }
    let concerned = embeddings.any(|touch| touch.affects(&fence.scope));
    Ok((!concerned).then_some(applied))
}

fn syncs_inline(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    cached: &CachedGraph,
) -> Result<bool, String> {
    if stored_rows(conn, model_id, dim, INLINE_SYNC_ROWS + 1)? <= INLINE_SYNC_ROWS {
        return Ok(true);
    }
    let Some(restored) = cached.restored_watermark.as_deref() else {
        return Ok(false);
    };
    let (watermark, _) =
        watermark_with_tail(conn, model_id, dim).map_err(|error| error.to_string())?;
    let epoch = lattice_graph_store::read_epoch(conn).map_err(|error| error.to_string())?;
    Ok(restored == state_token(&watermark, epoch.as_ref()))
}

/// Rows stored after the last sync that the graph lacks, newest first, and whether that is all.
fn missing_rows(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    cached: &CachedGraph,
) -> Result<(Vec<MissingRow>, bool), String> {
    let since = cached
        .watermark
        .as_ref()
        .map_or("", |(_, since, _)| since.as_str());
    let mut statement = conn
        .prepare_cached(
            "SELECT item_id, COALESCE(text_hash, ''), embedding
             FROM vector_embeddings
             WHERE embedding_model=?1 AND embedding_dim=?2 AND (indexed_at >= ?3 OR rowid > ?4)
             ORDER BY indexed_at DESC, rowid DESC",
        )
        .map_err(|error| error.to_string())?;
    let mut rows = statement
        .query(rusqlite::params![
            model_id,
            dim as i64,
            since,
            cached.tail_rowid
        ])
        .map_err(|error| error.to_string())?;
    let mut missing = Vec::new();
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        let item_id: String = row.get(0).map_err(|error| error.to_string())?;
        let text_hash: String = row.get(1).map_err(|error| error.to_string())?;
        if cached.graph.holds(&item_id, &text_hash) {
            continue;
        }
        if missing.len() == MERGE_ROWS {
            return Ok((missing, false));
        }
        let blob = row
            .get_ref(2)
            .and_then(|value| Ok(value.as_blob()?))
            .map_err(|error| error.to_string())?;
        if let Some(vector) = decode_f32_blob(blob, dim) {
            missing.push(MissingRow { item_id, vector });
        }
    }
    Ok((missing, true))
}

fn merge(graph: &NativeHnswGraph, missing: &[MissingRow], query: &[f64], k: usize) -> Vec<String> {
    let unit = normalize(&query.iter().map(|value| *value as f32).collect::<Vec<_>>());
    let fresh = missing
        .iter()
        .filter(|row| row.vector.len() == unit.len())
        .map(|row| (row.item_id.clone(), dot(&unit, &normalize(&row.vector))));
    let known = graph
        .query_scored(query, k)
        .into_iter()
        .filter(|(id, _)| missing.iter().all(|row| row.item_id != *id));
    let mut scored: Vec<(String, f32)> = fresh.chain(known).collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored.truncate(k);
    scored.into_iter().map(|(id, _)| id).collect()
}

#[cfg(test)]
#[path = "fence_tests.rs"]
mod tests;
