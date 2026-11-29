use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use rusqlite::{Connection, OpenFlags};

const MAX_NEIGHBORS: usize = 24;
const EF_CONSTRUCTION: usize = 64;
const TOMBSTONE_REBUILD_RATIO: f64 = 0.20;

#[derive(Clone, Copy, PartialEq)]
struct ScoredSlot {
    score: f32,
    slot: usize,
}

impl Eq for ScoredSlot {}

impl Ord for ScoredSlot {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .partial_cmp(&other.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| other.slot.cmp(&self.slot))
    }
}

impl PartialOrd for ScoredSlot {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone)]
struct MinScored(ScoredSlot);

impl PartialEq for MinScored {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for MinScored {}
impl Ord for MinScored {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.cmp(&self.0)
    }
}
impl PartialOrd for MinScored {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct GraphNode {
    item_id: String,
    text_hash: String,
    unit_vec: Vec<f32>,
    neighbors: Vec<usize>,
    deleted: bool,
}

pub struct NativeHnswGraph {
    dim: usize,
    nodes: Vec<GraphNode>,
    by_id: HashMap<String, usize>,
    deleted_slots: usize,
}

impl NativeHnswGraph {
    pub fn new(dim: usize) -> Self {
        Self {
            dim,
            nodes: Vec::new(),
            by_id: HashMap::new(),
            deleted_slots: 0,
        }
    }

    pub fn active_len(&self) -> usize {
        self.by_id.len()
    }

    fn dot(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
    }

    fn normalize(raw: &[f32]) -> Vec<f32> {
        let norm = raw
            .iter()
            .map(|x| (*x as f64) * (*x as f64))
            .sum::<f64>()
            .sqrt();
        if norm <= 1e-12 {
            return vec![0.0; raw.len()];
        }
        let inv = (1.0 / norm) as f32;
        raw.iter().map(|x| *x * inv).collect()
    }

    fn entry_slots(&self) -> Vec<usize> {
        let n = self.nodes.len();
        if n == 0 {
            return Vec::new();
        }
        let mut seeds = Vec::new();
        for probe in [0, n / 4, n / 2, (n * 3) / 4, n.saturating_sub(1)] {
            if let Some(idx) = (probe..n)
                .chain(0..probe)
                .find(|&slot| !self.nodes[slot].deleted)
            {
                if !seeds.contains(&idx) {
                    seeds.push(idx);
                }
            }
        }
        seeds
    }

    fn beam_search(&self, query: &[f32], ef: usize) -> Vec<ScoredSlot> {
        let seeds = self.entry_slots();
        if seeds.is_empty() {
            return Vec::new();
        }
        let ef = ef.max(1);
        let mut visited = vec![false; self.nodes.len()];
        let mut candidates = BinaryHeap::new();
        let mut results: BinaryHeap<MinScored> = BinaryHeap::new();

        for entry in seeds {
            visited[entry] = true;
            let entry_score = Self::dot(query, &self.nodes[entry].unit_vec);
            let start = ScoredSlot {
                score: entry_score,
                slot: entry,
            };
            candidates.push(start);
            if !self.nodes[entry].deleted {
                results.push(MinScored(start));
                if results.len() > ef {
                    results.pop();
                }
            }
        }

        while let Some(curr) = candidates.pop() {
            if results.len() >= ef {
                if let Some(worst) = results.peek() {
                    if curr.score < worst.0.score {
                        break;
                    }
                }
            }
            for &nbr in &self.nodes[curr.slot].neighbors {
                if visited[nbr] {
                    continue;
                }
                visited[nbr] = true;
                let s = Self::dot(query, &self.nodes[nbr].unit_vec);
                let should_explore =
                    results.len() < ef || results.peek().is_some_and(|w| s > w.0.score);
                if should_explore {
                    let item = ScoredSlot {
                        score: s,
                        slot: nbr,
                    };
                    candidates.push(item);
                    if !self.nodes[nbr].deleted {
                        results.push(MinScored(item));
                        if results.len() > ef {
                            results.pop();
                        }
                    }
                }
            }
        }

        let mut out: Vec<ScoredSlot> = results.into_iter().map(|m| m.0).collect();
        out.sort_by(|a, b| b.cmp(a));
        out
    }

    pub fn upsert(&mut self, item_id: String, text_hash: String, raw_vec: &[f32]) {
        if raw_vec.len() != self.dim {
            return;
        }
        let unit_vec = Self::normalize(raw_vec);
        if let Some(&existing) = self.by_id.get(&item_id) {
            if self.nodes[existing].text_hash == text_hash
                && self.nodes[existing].unit_vec == unit_vec
            {
                return;
            }
            self.nodes[existing].deleted = true;
            self.deleted_slots += 1;
            self.by_id.remove(&item_id);
        }

        let near = self.beam_search(&unit_vec, EF_CONSTRUCTION);
        let neighbors: Vec<usize> = near
            .into_iter()
            .take(MAX_NEIGHBORS)
            .map(|s| s.slot)
            .collect();

        let new_slot = self.nodes.len();
        self.nodes.push(GraphNode {
            item_id: item_id.clone(),
            text_hash,
            unit_vec,
            neighbors: neighbors.clone(),
            deleted: false,
        });
        self.by_id.insert(item_id, new_slot);

        for nbr in neighbors {
            if !self.nodes[nbr].neighbors.contains(&new_slot) {
                self.nodes[nbr].neighbors.push(new_slot);
                if self.nodes[nbr].neighbors.len() > MAX_NEIGHBORS * 2 {
                    let nbr_vec = self.nodes[nbr].unit_vec.clone();
                    let current_list = self.nodes[nbr].neighbors.clone();
                    let mut rescored: Vec<(f32, usize)> = current_list
                        .into_iter()
                        .filter(|&slot| !self.nodes[slot].deleted)
                        .map(|slot| (Self::dot(&nbr_vec, &self.nodes[slot].unit_vec), slot))
                        .collect();
                    rescored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
                    rescored.truncate(MAX_NEIGHBORS);
                    self.nodes[nbr].neighbors =
                        rescored.into_iter().map(|(_, slot)| slot).collect();
                }
            }
        }
    }

    pub fn remove_missing(&mut self, present_ids: &HashSet<String>) -> bool {
        let stale_ids: Vec<String> = self
            .by_id
            .keys()
            .filter(|id| !present_ids.contains(*id))
            .cloned()
            .collect();
        for id in stale_ids {
            if let Some(slot) = self.by_id.remove(&id) {
                if !self.nodes[slot].deleted {
                    self.nodes[slot].deleted = true;
                    self.deleted_slots += 1;
                }
            }
        }
        let total = self.nodes.len();
        total >= 16 && (self.deleted_slots as f64 / total as f64) > TOMBSTONE_REBUILD_RATIO
    }

    pub fn query(&self, raw_query: &[f64], k: usize) -> Vec<String> {
        if raw_query.len() != self.dim || self.by_id.is_empty() {
            return Vec::new();
        }
        let q32: Vec<f32> = raw_query.iter().map(|v| *v as f32).collect();
        let unit_q = Self::normalize(&q32);
        let ef = (k.saturating_mul(4)).max(128);
        self.beam_search(&unit_q, ef)
            .into_iter()
            .take(k)
            .map(|hit| self.nodes[hit.slot].item_id.clone())
            .collect()
    }
}

fn decode_f32_blob(blob: &[u8], dim: usize) -> Option<Vec<f32>> {
    if blob.len() == dim * 4 {
        Some(
            (0..dim)
                .map(|idx| {
                    let off = idx * 4;
                    f32::from_le_bytes([blob[off], blob[off + 1], blob[off + 2], blob[off + 3]])
                })
                .collect(),
        )
    } else if blob.len() == dim * 8 {
        Some(
            (0..dim)
                .map(|idx| {
                    let off = idx * 8;
                    f64::from_le_bytes([
                        blob[off],
                        blob[off + 1],
                        blob[off + 2],
                        blob[off + 3],
                        blob[off + 4],
                        blob[off + 5],
                        blob[off + 6],
                        blob[off + 7],
                    ]) as f32
                })
                .collect(),
        )
    } else {
        None
    }
}

const MAX_CACHED_GRAPHS: usize = 32;

struct CachedGraph {
    monitor: Connection,
    version: Option<i64>,
    watermark: Option<(i64, String, i64)>,
    graph: NativeHnswGraph,
}

type NativeGraphs = HashMap<(std::path::PathBuf, String, usize), CachedGraph>;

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

pub fn query_native_hnsw(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    query_vector: &[f64],
    k: usize,
) -> Result<(Vec<String>, usize), String> {
    if std::env::var("LATTICEAI_NATIVE_HNSW").is_ok_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    }) {
        return Err("LATTICEAI_NATIVE_HNSW disables native HNSW".into());
    }

    if let Some(path) = conn
        .path()
        .filter(|p| !p.is_empty() && conn.is_autocommit())
    {
        let path = Path::new(path).to_path_buf();
        let key = (path, model_id.to_owned(), dim);
        let mut guard = cache()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let cached = match guard.get_mut(&key) {
            Some(cached) => cached,
            None => {
                if guard.len() >= MAX_CACHED_GRAPHS {
                    if let Some(evict) = guard.keys().next().cloned() {
                        guard.remove(&evict);
                    }
                }
                let monitor = Connection::open_with_flags(&key.0, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .map_err(|e| e.to_string())?;
                guard.entry(key).or_insert(CachedGraph {
                    monitor,
                    version: None,
                    watermark: None,
                    graph: NativeHnswGraph::new(dim),
                })
            }
        };
        let version: i64 = cached
            .monitor
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        if cached.version != Some(version) {
            let watermark =
                vector_watermark(&cached.monitor, model_id, dim).map_err(|e| e.to_string())?;
            if cached.watermark.as_ref() != Some(&watermark) {
                cached.version = None;
                cached.watermark = None;
                sync_graph_with_conn(&cached.monitor, model_id, dim, &mut cached.graph)
                    .map_err(|e| e.to_string())?;
                cached.watermark = Some(watermark);
            }
            cached.version = Some(version);
        }
        Ok((
            cached.graph.query(query_vector, k),
            cached.graph.active_len(),
        ))
    } else {
        let mut graph = NativeHnswGraph::new(dim);
        sync_graph_with_conn(conn, model_id, dim, &mut graph).map_err(|e| e.to_string())?;
        Ok((graph.query(query_vector, k), graph.active_len()))
    }
}

fn vector_watermark(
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

fn sync_graph_with_conn(
    conn: &Connection,
    model_id: &str,
    dim: usize,
    graph: &mut NativeHnswGraph,
) -> rusqlite::Result<()> {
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
        let mut rebuilt = NativeHnswGraph::new(dim);
        for node in graph.nodes.iter().filter(|node| !node.deleted) {
            rebuilt.upsert(node.item_id.clone(), node.text_hash.clone(), &node.unit_vec);
        }
        *graph = rebuilt;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidating_a_restored_database_admits_older_vectors() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("brain.sqlite");
        let conn = Connection::open(&db).unwrap();
        std::fs::write(
            db.with_extension("hnsw.meta.json"),
            r#"{"embedding_model":"legacy","embedding_dim":384}"#,
        )
        .unwrap();
        conn.execute_batch(
            "CREATE TABLE vector_embeddings (
            item_id TEXT, text_hash TEXT, embedding BLOB, indexed_at TEXT,
            embedding_model TEXT, embedding_dim INTEGER
        )",
        )
        .unwrap();
        let vector = [1.0_f32, 0.0]
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        let insert = |id, at| {
            conn.execute(
                "INSERT INTO vector_embeddings VALUES (?1, ?1, ?2, ?3, 'model', 2)",
                rusqlite::params![id, vector, at],
            )
            .unwrap();
        };
        insert("existing", "2026-11-29");
        assert_eq!(
            query_native_hnsw(&conn, "model", 2, &[1.0, 0.0], 5)
                .unwrap()
                .1,
            1
        );
        insert("ingested", "2026-11-30");
        let another_reader = Connection::open(&db).unwrap();
        let (hits, count) = query_native_hnsw(&another_reader, "model", 2, &[1.0, 0.0], 5).unwrap();
        assert_eq!(count, 2);
        assert!(hits.iter().any(|id| id == "ingested"));
        conn.execute(
            "DELETE FROM vector_embeddings WHERE item_id = 'ingested'",
            [],
        )
        .unwrap();
        insert("restored", "2026-11-27");
        invalidate_db(&db);
        let (hits, count) = query_native_hnsw(&conn, "model", 2, &[1.0, 0.0], 5).unwrap();
        assert_eq!(count, 2);
        assert!(hits.iter().any(|id| id == "restored"));
        invalidate_db(&db);
    }

    #[test]
    fn native_hnsw_supports_incremental_upsert_and_tombstone_delete() {
        let mut g = NativeHnswGraph::new(4);
        g.upsert("a".into(), "h1".into(), &[1.0, 0.0, 0.0, 0.0]);
        g.upsert("b".into(), "h2".into(), &[0.0, 1.0, 0.0, 0.0]);
        g.upsert("c".into(), "h3".into(), &[0.9, 0.1, 0.0, 0.0]);

        let hits = g.query(&[1.0, 0.0, 0.0, 0.0], 2);
        assert_eq!(hits[0], "a");
        assert!(hits.contains(&"c".to_string()));

        let present: HashSet<String> = ["b".to_string(), "c".to_string()].into_iter().collect();
        g.remove_missing(&present);
        let hits2 = g.query(&[1.0, 0.0, 0.0, 0.0], 2);
        assert!(!hits2.contains(&"a".to_string()));
        assert_eq!(hits2[0], "c");
    }
}
