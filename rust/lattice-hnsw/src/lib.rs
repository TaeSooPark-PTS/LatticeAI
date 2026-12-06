pub mod arena;
mod graph;
mod links;
mod rows;
pub mod simd;
pub mod snapshot;
pub mod snapshot_v2;
mod visited;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use rusqlite::{Connection, OpenFlags};

pub use graph::{
    level_for, NativeHnswGraph, EF_CONSTRUCTION, MAX_LEVEL, MAX_NEIGHBORS, MAX_NEIGHBORS_LAYER0,
};
pub use snapshot::{
    decode as decode_snapshot, decode_from_reader, decode_stored_snapshot,
    encode as encode_snapshot, encoded_len as encoded_snapshot_len, load_snapshot, save_snapshot,
    snapshot_key, snapshots_enabled, watermark_token, SnapshotError, StoredSnapshot, SNAPSHOT_ENV,
    SNAPSHOT_MAGIC, SNAPSHOT_VERSION,
};

const MAX_CACHED_GRAPHS: usize = 32;
const SNAPSHOT_MIN_INTERVAL: Duration = Duration::from_secs(2);
const SNAPSHOT_WORKSPACE: &str = "default";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HnswCacheStats {
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub syncs: u64,
    pub snapshot_loads: u64,
    pub snapshot_saves: u64,
    pub snapshot_failures: u64,
}

static CACHE_HITS: AtomicU64 = AtomicU64::new(0);
static CACHE_MISSES: AtomicU64 = AtomicU64::new(0);
static SYNCS: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_LOADS: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_SAVES: AtomicU64 = AtomicU64::new(0);
static SNAPSHOT_FAILURES: AtomicU64 = AtomicU64::new(0);

pub fn cache_stats() -> HnswCacheStats {
    HnswCacheStats {
        cache_hits: CACHE_HITS.load(Ordering::Relaxed),
        cache_misses: CACHE_MISSES.load(Ordering::Relaxed),
        syncs: SYNCS.load(Ordering::Relaxed),
        snapshot_loads: SNAPSHOT_LOADS.load(Ordering::Relaxed),
        snapshot_saves: SNAPSHOT_SAVES.load(Ordering::Relaxed),
        snapshot_failures: SNAPSHOT_FAILURES.load(Ordering::Relaxed),
    }
}

pub fn resident_bytes() -> usize {
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .values()
        .map(|cached| cached.graph.heap_bytes())
        .sum()
}

pub fn evict_largest(target_bytes: u64) -> u64 {
    let mut guard = cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut sized: Vec<_> = guard
        .iter()
        .map(|(key, cached)| (cached.graph.heap_bytes() as u64, key.clone()))
        .collect();
    sized.sort_by_key(|entry| std::cmp::Reverse(entry.0));
    let mut freed = 0u64;
    for (bytes, key) in sized {
        if freed >= target_bytes {
            break;
        }
        if guard.remove(&key).is_some() {
            freed = freed.saturating_add(bytes);
        }
    }
    freed
}

pub fn has_cached_model(model_id: &str) -> bool {
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .keys()
        .any(|(_, model, _)| model == model_id)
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

struct CachedGraph {
    monitor: Connection,
    version: Option<i64>,
    watermark: Option<(i64, String, i64)>,
    restored_watermark: Option<String>,
    saved_watermark: Option<String>,
    last_saved: Option<Instant>,
    graph: NativeHnswGraph,
}

type NativeGraphs = HashMap<(PathBuf, String, usize), CachedGraph>;

static NATIVE_CACHE: OnceLock<Mutex<NativeGraphs>> = OnceLock::new();

fn cache() -> &'static Mutex<NativeGraphs> {
    NATIVE_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn invalidate_db(path: &Path) {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(db_path, _, _), _| {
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
        match load_snapshot(&monitor, model_id, dim) {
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
        monitor,
        version: None,
        watermark: None,
        saved_watermark: restored_watermark.clone(),
        restored_watermark,
        last_saved: None,
        graph,
    })
}

fn persist(path: &Path, model_id: &str, cached: &mut CachedGraph, token: String) {
    if !snapshots_enabled() || cached.saved_watermark.as_deref() == Some(token.as_str()) {
        return;
    }
    if cached
        .last_saved
        .is_some_and(|at| at.elapsed() < SNAPSHOT_MIN_INTERVAL)
    {
        return;
    }
    let outcome = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .and_then(|conn| {
        conn.busy_timeout(Duration::from_millis(200))?;
        Ok(conn)
    })
    .map_err(SnapshotError::from)
    .and_then(|conn| save_snapshot(&conn, SNAPSHOT_WORKSPACE, model_id, &token, &cached.graph));
    cached.last_saved = Some(Instant::now());
    match outcome {
        Ok(true) => {
            bump(&SNAPSHOT_SAVES);
            cached.saved_watermark = Some(token);
        }
        Ok(false) => {}
        Err(_) => bump(&SNAPSHOT_FAILURES),
    }
}

fn refresh(
    path: &Path,
    model_id: &str,
    dim: usize,
    cached: &mut CachedGraph,
) -> Result<(), String> {
    let version: i64 = cached
        .monitor
        .query_row("PRAGMA data_version", [], |row| row.get(0))
        .map_err(|e| e.to_string())?;
    if cached.version == Some(version) {
        bump(&CACHE_HITS);
        return Ok(());
    }
    let watermark = vector_watermark(&cached.monitor, model_id, dim).map_err(|e| e.to_string())?;
    if cached.watermark.as_ref() == Some(&watermark) {
        cached.version = Some(version);
        bump(&CACHE_HITS);
        return Ok(());
    }
    let token = watermark_token(&watermark);
    if cached.restored_watermark.take().as_deref() != Some(token.as_str()) {
        cached.version = None;
        cached.watermark = None;
        sync_graph_with_conn(&cached.monitor, model_id, dim, &mut cached.graph)
            .map_err(|e| e.to_string())?;
        persist(path, model_id, cached, token);
    }
    cached.watermark = Some(watermark);
    cached.version = Some(version);
    Ok(())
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
        let mut graph = NativeHnswGraph::new(dim);
        sync_graph_with_conn(conn, model_id, dim, &mut graph).map_err(|e| e.to_string())?;
        return Ok((graph.query(query_vector, k), graph.active_len()));
    };
    let key = (Path::new(path).to_path_buf(), model_id.to_owned(), dim);
    let mut guard = cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !guard.contains_key(&key) {
        bump(&CACHE_MISSES);
        if guard.len() >= MAX_CACHED_GRAPHS {
            if let Some(evict) = guard.keys().next().cloned() {
                guard.remove(&evict);
            }
        }
        let opened = open_cached(&key.0, model_id, dim)?;
        guard.insert(key.clone(), opened);
    }
    let Some(cached) = guard.get_mut(&key) else {
        return Err("native HNSW cache entry vanished".into());
    };
    refresh(&key.0, model_id, dim, cached)?;
    Ok((
        cached.graph.query(query_vector, k),
        cached.graph.active_len(),
    ))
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
    if graph.remove_missing(&present) {
        *graph = graph.compacted();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
