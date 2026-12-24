pub mod arena;
mod cache;
mod catch_up;
mod fence;
mod graph;
mod links;
mod rows;
pub mod simd;
pub mod snapshot;
pub mod snapshot_v2;
pub mod upkeep;
mod visited;

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;
mod external;

use cache::{GraphCache, GraphKey};

use lattice_graph_store::read_epoch;
use lattice_store_api::epoch::GraphEpoch;
use rusqlite::{Connection, OpenFlags};

pub use fence::{query_fenced, FenceState, FencedCandidates};
pub use graph::{
    level_for, NativeHnswGraph, EF_CONSTRUCTION, MAX_LEVEL, MAX_NEIGHBORS, MAX_NEIGHBORS_LAYER0,
};
pub use snapshot::{
    decode as decode_snapshot, decode_from_reader, decode_stored_snapshot,
    encode as encode_snapshot, encoded_len as encoded_snapshot_len, load_snapshot, save_snapshot,
    snapshot_key, snapshots_enabled, watermark_token, SnapshotError, StoredSnapshot, SNAPSHOT_ENV,
    SNAPSHOT_MAGIC, SNAPSHOT_VERSION,
};

/// Indexes up to this size are brought up to date by the reader itself.
pub const INLINE_SYNC_ROWS: i64 = 2_000;
const MAX_CACHED_GRAPHS: usize = 32;
const COMPACT_AFTER: Duration = Duration::from_secs(60);
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HnswCacheStats {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub syncs: u64,
    pub incremental_syncs: u64,
    pub snapshot_loads: u64,
    pub snapshot_saves: u64,
    pub snapshot_failures: u64,
    pub catch_up_failures: u64,
}

static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static CACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static SYNCS: AtomicU64 = AtomicU64::new(0);
static INCREMENTAL_SYNCS: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_LOADS: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_SAVES: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_FAILURES: AtomicU64 = AtomicU64::new(0);
static CATCH_UP_FAILURES: AtomicU64 = AtomicU64::new(0);

pub fn cache_stats() -> HnswCacheStats {
    HnswCacheStats {
        cache_hits: CACHE_HITS.load(Ordering::Relaxed),
        cache_misses: CACHE_MISSES.load(Ordering::Relaxed),
        syncs: SYNCS.load(Ordering::Relaxed),
        incremental_syncs: INCREMENTAL_SYNCS.load(Ordering::Relaxed),
        snapshot_loads: SNAPSHOT_LOADS.load(Ordering::Relaxed),
        snapshot_saves: SNAPSHOT_SAVES.load(Ordering::Relaxed),
        snapshot_failures: SNAPSHOT_FAILURES.load(Ordering::Relaxed),
        catch_up_failures: CATCH_UP_FAILURES.load(Ordering::Relaxed),
    }
}

pub fn resident_bytes() -> usize {
    cache().resident_bytes()
}

pub fn evict_largest(target_bytes: u64) -> u64 {
    cache().evict_largest(target_bytes)
}

pub fn has_cached_model(model_id: &str) -> bool {
    cache().any_key(|(_, model, _)| model == model_id)
}

fn bump(counter: &AtomicU64) {
    counter.fetch_add(1, Ordering::Relaxed);
}

pub fn decode_f32_blob(blob: &[u8], dim: usize) -> Option<Vec<f32>> {
    if blob.len() == dim * 4 {
        Some(
            blob.as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect(),
        )
    } else if blob.len() == dim * 8 {
        Some(
            blob.as_chunks::<8>()
                .0
                .iter()
                .map(|c| f64::from_le_bytes(*c) as f32)
                .collect(),
        )
    } else {
        None
    }
}

type Watermark = (i64, String, i64);

struct CachedGraph {
    monitor: Mutex<Connection>,
    version: Option<i64>,
    watermark: Option<Watermark>,
    /// The commit position the graph is known to have applied.
    applied: Option<GraphEpoch>,
    tail_rowid: i64,
    restored_watermark: Option<String>,
    dirty: usize,
    graph: NativeHnswGraph,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refresh {
    Unchanged,
    Restored,
    Appended,
    Rebuilt,
}

static NATIVE_CACHE: OnceLock<GraphCache> = OnceLock::new();

/// Tests that rely on their graph staying cached read this. A test that empties the cache writes it.
#[cfg(test)]
pub(crate) static CACHE_USERS: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn cache() -> &'static GraphCache {
    NATIVE_CACHE.get_or_init(|| GraphCache::new(MAX_CACHED_GRAPHS))
}

pub fn invalidate_db(path: &Path) {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    cache().retain(|(db_path, _, _)| {
        db_path != &path
            && db_path
                .canonicalize()
                .map_or(true, |canonical| canonical != path)
    });
}

fn native_disabled() -> bool {
    std::env::var("LATTICEAI_NATIVE_HNSW").is_ok_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}

fn open_cached(path: &Path, model_id: &str, dim: usize) -> Result<CachedGraph, String> {
    let monitor = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let mut graph = NativeHnswGraph::new(dim);
    let mut restored_watermark = None;
    if snapshots_enabled() {
        match external::load(path, model_id, dim) {
            Ok(Some(stored)) => {
                bump(&SNAPSHOT_LOADS);
                restored_watermark = Some(stored.watermark);
                graph = stored.graph;
            }
            Ok(None) => {}
            Err(_) => bump(&SNAPSHOT_FAILURES),
        }
    }
    Ok(CachedGraph {
        monitor: Mutex::new(monitor),
        version: None,
        watermark: None,
        applied: None,
        tail_rowid: 0,
        dirty: 0,
        restored_watermark,
        graph,
    })
}

fn persist(path: &Path, model: &str, cached: &mut CachedGraph, token: &str) {
    if store_snapshot(path, model, cached, token) {
        cached.dirty = 0;
    }
}

/// Whether the changes since the last snapshot are now on disk.
fn store_snapshot(path: &Path, model: &str, cached: &CachedGraph, token: &str) -> bool {
    if !snapshots_enabled() || cached.dirty == 0 {
        return false;
    }
    let saved = external::save(path, model, &cached.graph, token).is_ok();
    bump(if saved {
        &SNAPSHOT_SAVES
    } else {
        &SNAPSHOT_FAILURES
    });
    saved
}

/// Names the stored state a snapshot was taken from. Two lineages never share a token.
fn state_token(watermark: &Watermark, epoch: Option<&GraphEpoch>) -> String {
    let mark = watermark_token(watermark);
    match epoch {
        Some(epoch) => format!("{mark}|{:032x}", u128::from_be_bytes(epoch.lineage)),
        None => mark,
    }
}

/// Rebuilds the graphs that nobody queried for a minute and that hold too many dead nodes.
pub fn compact_idle() {
    for (_, entry) in cache().entries() {
        if !entry.idle_for(COMPACT_AFTER) || entry.catching_up.swap(true, Ordering::AcqRel) {
            continue;
        }
        let entry = catch_up::Running::new(entry);
        let rebuilt = entry
            .read()
            .as_ref()
            .filter(|cached| cached.graph.wants_rebuild())
            .map(|cached| {
                (
                    cached.applied,
                    cached.graph.slot_count(),
                    cached.graph.compacted(),
                )
            });
        let (Some((applied, slots, graph)), mut slot) = (rebuilt, entry.write()) else {
            continue;
        };
        let unchanged = |cached: &&mut CachedGraph| {
            cached.applied == applied && cached.graph.slot_count() == slots
        };
        if let Some(cached) = slot.as_mut().filter(unchanged) {
            cached.graph = graph;
            cached.dirty = cached.dirty.max(1);
            entry
                .bytes
                .store(cached.graph.heap_bytes(), Ordering::Relaxed);
        }
    }
}

pub fn flush_dirty() {
    for ((path, model, _), entry) in cache().entries() {
        if let Some(cached) = entry.write().as_mut() {
            if let Some(mark) = cached
                .watermark
                .as_ref()
                .map(|mark| state_token(mark, cached.applied.as_ref()))
            {
                if cached.graph.wants_rebuild() {
                    cached.graph = cached.graph.compacted();
                    cached.dirty = cached.dirty.max(1);
                }
                persist(&path, &model, cached, &mark);
            }
        }
    }
}

fn refresh(
    path: &Path,
    model_id: &str,
    dim: usize,
    cached: &mut CachedGraph,
) -> Result<Refresh, String> {
    let monitor = cached
        .monitor
        .get_mut()
        .unwrap_or_else(PoisonError::into_inner);
    let version: i64 = monitor
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if cached.version == Some(version) {
        bump(&CACHE_HITS);
        return Ok(Refresh::Unchanged);
    }
    let read = monitor.unchecked_transaction().map_err(|e| e.to_string())?;
    let epoch = read_epoch(&read).map_err(|e| e.to_string())?;
    if epoch.map(|epoch| epoch.lineage) != cached.applied.map(|epoch| epoch.lineage) {
        cached.watermark = None;
    }
    let (watermark, tail_rowid) =
        watermark_with_tail(&read, model_id, dim).map_err(|e| e.to_string())?;
    if cached.watermark.as_ref() == Some(&watermark) {
        cached.tail_rowid = tail_rowid;
        cached.applied = epoch;
        cached.version = Some(version);
        bump(&CACHE_HITS);
        return Ok(Refresh::Unchanged);
    }
    let token = state_token(&watermark, epoch.as_ref());
    let outcome = if cached.restored_watermark.take().as_deref() == Some(token.as_str()) {
        Refresh::Restored
    } else {
        cached.version = None;
        let slots = cached.graph.slot_count();
        let live = cached.graph.active_len();
        let previous = cached.watermark.take();
        let appended = match previous {
            Some((_, since, _)) if since <= watermark.1 => {
                append_since(
                    &read,
                    model_id,
                    dim,
                    &since,
                    cached.tail_rowid,
                    &mut cached.graph,
                )
                .map_err(|e| e.to_string())?
                    && i64::try_from(cached.graph.active_len()).ok() == Some(watermark.0)
            }
            _ => false,
        };
        if !appended {
            sync_graph_with_conn(&read, model_id, dim, &mut cached.graph)
                .map_err(|e| e.to_string())?;
        }
        drop(read);
        let inserted = cached.graph.slot_count().saturating_sub(slots);
        cached.dirty = cached.dirty.saturating_add(
            inserted
                .max(live.saturating_sub(cached.graph.active_len()))
                .max(1),
        );
        if cached.dirty >= 512.max(cached.graph.active_len().div_ceil(50)) {
            persist(path, model_id, cached, &token);
        }
        if appended {
            Refresh::Appended
        } else {
            Refresh::Rebuilt
        }
    };
    cached.watermark = Some(watermark);
    cached.applied = epoch;
    cached.tail_rowid = tail_rowid;
    cached.version = Some(version);
    Ok(outcome)
}

pub fn query_native_hnsw(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    query_vector: &[f64],
    k: usize,
) -> Result<(Vec<String>, usize), String> {
    if native_disabled() {
        return Err("LATTICEAI_NATIVE_HNSW disables native HNSW".into());
    }
    let Some(path) = conn
        .path()
        .filter(|p| !p.is_empty() && conn.is_autocommit())
    else {
        let rows = stored_rows(conn, model_id, dim, INLINE_SYNC_ROWS + 1)?;
        if rows > INLINE_SYNC_ROWS {
            return Err("a transaction or in-memory store of this size has no index".into());
        }
        let mut graph = NativeHnswGraph::new(dim);
        sync_graph_with_conn(conn, model_id, dim, &mut graph).map_err(|e| e.to_string())?;
        return Ok((graph.query(query_vector, k), graph.active_len()));
    };
    let key: GraphKey = (Path::new(path).to_path_buf(), model_id.to_owned(), dim);
    let checkout = cache().checkout(&key);
    if checkout.miss {
        bump(&CACHE_MISSES);
    }
    checkout.entry.touch();
    let mut slot = checkout.entry.write();
    if slot.is_none() {
        *slot = Some(open_cached(&key.0, model_id, dim)?);
    }
    let Some(cached) = slot.as_mut() else {
        return Err("native HNSW cache entry vanished".into());
    };
    if refresh(&key.0, model_id, dim, cached)? != Refresh::Unchanged {
        checkout
            .entry
            .bytes
            .store(cached.graph.heap_bytes(), Ordering::Relaxed);
    }
    Ok((
        cached.graph.query(query_vector, k),
        cached.graph.active_len(),
    ))
}

/// How many vectors of a model are stored, counted up to `limit`.
fn stored_rows(conn: &Connection, model_id: &str, dim: usize, limit: i64) -> Result<i64, String> {
    conn.query_row(
        "SELECT COUNT(*) FROM (SELECT 1 FROM vector_embeddings
         WHERE embedding_model=?1 AND embedding_dim=?2 LIMIT ?3)",
        rusqlite::params![model_id, dim as i64, limit],
        |row| row.get(0),
    )
    .map_err(|error| error.to_string())
}

pub fn vector_watermark(
    conn: &Connection,
    model_id: &str,
    dim: usize,
) -> rusqlite::Result<(i64, String, i64)> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(indexed_at), ''), COALESCE(SUM(rowid), 0)
         FROM vector_embeddings WHERE embedding_model=?1 AND embedding_dim=?2",
        rusqlite::params![model_id, dim as i64],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
}

fn watermark_with_tail(
    conn: &Connection,
    model_id: &str,
    dim: usize,
) -> rusqlite::Result<(Watermark, i64)> {
    conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(indexed_at), ''), COALESCE(SUM(rowid), 0),
                COALESCE(MAX(rowid), 0)
         FROM vector_embeddings WHERE embedding_model=?1 AND embedding_dim=?2",
        rusqlite::params![model_id, dim as i64],
        |row| Ok(((row.get(0)?, row.get(1)?, row.get(2)?), row.get(3)?)),
    )
}

fn append_since(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    since: &str,
    tail_rowid: i64,
    graph: &mut NativeHnswGraph,
) -> rusqlite::Result<bool> {
    bump(&INCREMENTAL_SYNCS);
    let mut stmt = conn.prepare(
        "SELECT item_id, COALESCE(text_hash, ''), embedding
         FROM vector_embeddings
         WHERE embedding_model=?1 AND embedding_dim=?2 AND (indexed_at >= ?3 OR rowid > ?4)
         ORDER BY indexed_at ASC, item_id ASC",
    )?;
    let rows = stmt.query_map(
        rusqlite::params![model_id, dim as i64, since, tail_rowid],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        },
    )?;
    for row in rows {
        let (id, hash, blob) = row?;
        let Some(vector) = decode_f32_blob(&blob, dim) else {
            return Ok(false);
        };
        graph.upsert(id, hash, &vector);
    }
    Ok(true)
}

pub fn sync_graph_with_conn(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    graph: &mut NativeHnswGraph,
) -> rusqlite::Result<()> {
    bump(&SYNCS);
    let mut stmt = conn.prepare(
        "SELECT item_id, COALESCE(text_hash, ''), embedding
         FROM vector_embeddings WHERE embedding_model=?1 AND embedding_dim=?2
         ORDER BY indexed_at ASC, item_id ASC",
    )?;
    let vectors = stmt.query_map(rusqlite::params![model_id, dim as i64], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Vec<u8>>(2)?,
        ))
    })?;
    let mut present = HashSet::new();
    for vector in vectors {
        let (id, hash, blob) = vector?;
        if let Some(vector) = decode_f32_blob(&blob, dim) {
            present.insert(id.clone());
            graph.upsert(id, hash, &vector);
        }
    }
    graph.remove_missing(&present);
    Ok(())
}

#[cfg(test)]
mod tests;
