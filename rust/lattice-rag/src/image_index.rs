use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_harness_api::{HarnessError, HarnessResult};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

pub const IMAGE_INDEX_FILE: &str = "image_index.sqlite3";
pub const MAX_TOP_K: usize = 100;
pub const MAX_SOURCE_LEN: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageEntry {
    pub owner: String,
    pub id: String,
    pub source: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageHit {
    pub id: String,
    pub source: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub score: f32,
    pub indexed_at: i64,
}

pub struct ImageIndex {
    path: PathBuf,
    conn: Mutex<Connection>,
}

impl std::fmt::Debug for ImageIndex {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ImageIndex")
            .field("path", &self.path)
            .finish()
    }
}

fn storage(error: impl std::fmt::Display) -> HarnessError {
    HarnessError::Storage {
        detail: format!("image index: {error}"),
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

pub fn encode_vector(vector: &[f32]) -> Vec<u8> {
    vector
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

pub fn decode_vector(bytes: &[u8]) -> Option<Vec<f32>> {
    let (chunks, rest) = bytes.as_chunks::<4>();
    if !rest.is_empty() {
        return None;
    }
    Some(
        chunks
            .iter()
            .map(|chunk| f32::from_le_bytes(*chunk))
            .collect(),
    )
}

pub fn cosine(left: &[f32], right: &[f32]) -> Option<f32> {
    if left.len() != right.len() || left.is_empty() {
        return None;
    }
    let dot: f32 = left.iter().zip(right).map(|(a, b)| a * b).sum();
    let left_norm = left.iter().map(|v| v * v).sum::<f32>().sqrt();
    let right_norm = right.iter().map(|v| v * v).sum::<f32>().sqrt();
    if left_norm == 0.0 || right_norm == 0.0 || !dot.is_finite() {
        return None;
    }
    Some(dot / (left_norm * right_norm))
}

pub fn rank<I>(query: &[f32], candidates: I, top_k: usize) -> Vec<(usize, f32)>
where
    I: IntoIterator<Item = Vec<f32>>,
{
    let mut scored: Vec<(usize, f32)> = candidates
        .into_iter()
        .enumerate()
        .filter_map(|(index, vector)| cosine(query, &vector).map(|score| (index, score)))
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    scored.truncate(top_k);
    scored
}

fn clamp_u32(value: i64) -> u32 {
    u32::try_from(value).unwrap_or(0)
}

impl ImageIndex {
    pub fn open(path: &Path) -> HarnessResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(storage)?;
        }
        let conn = lattice_base::store::sealed::connect_to_write(path).map_err(storage)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS image_vectors (
                 owner TEXT NOT NULL,
                 id TEXT NOT NULL,
                 model_id TEXT NOT NULL,
                 source TEXT NOT NULL,
                 sha256 TEXT NOT NULL,
                 width INTEGER NOT NULL,
                 height INTEGER NOT NULL,
                 dim INTEGER NOT NULL,
                 vector BLOB NOT NULL,
                 indexed_at INTEGER NOT NULL,
                 PRIMARY KEY (owner, id, model_id)
             );
             CREATE INDEX IF NOT EXISTS image_vectors_model ON image_vectors(owner, model_id);",
        )
        .map_err(storage)?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    pub fn open_in(data_dir: &Path) -> HarnessResult<Self> {
        Self::open(&data_dir.join(IMAGE_INDEX_FILE))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn conn(&self) -> HarnessResult<std::sync::MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| HarnessError::internal("image index lock poisoned"))
    }

    pub fn upsert(&self, entry: &ImageEntry, model_id: &str, vector: &[f32]) -> HarnessResult<()> {
        if entry.id.trim().is_empty() || entry.owner.trim().is_empty() {
            return Err(HarnessError::invalid(
                "image entries need an owner and an id",
            ));
        }
        if entry.source.len() > MAX_SOURCE_LEN {
            return Err(HarnessError::invalid(format!(
                "image source must be at most {MAX_SOURCE_LEN} bytes"
            )));
        }
        if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
            return Err(HarnessError::invalid(
                "image vector must be finite and non-empty",
            ));
        }
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO image_vectors (owner, id, model_id, source, sha256, width, height, dim, vector, indexed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(owner, id, model_id) DO UPDATE SET
                 source = excluded.source, sha256 = excluded.sha256, width = excluded.width,
                 height = excluded.height, dim = excluded.dim, vector = excluded.vector,
                 indexed_at = excluded.indexed_at",
            params![
                entry.owner,
                entry.id,
                model_id,
                entry.source,
                entry.sha256,
                i64::from(entry.width),
                i64::from(entry.height),
                i64::try_from(vector.len()).unwrap_or(i64::MAX),
                encode_vector(vector),
                now(),
            ],
        )
        .map_err(storage)?;
        Ok(())
    }

    pub fn remove(&self, owner: &str, id: &str) -> HarnessResult<usize> {
        let conn = self.conn()?;
        conn.execute(
            "DELETE FROM image_vectors WHERE owner = ?1 AND id = ?2",
            params![owner, id],
        )
        .map_err(storage)
    }

    pub fn count(&self, owner: &str, model_id: &str) -> HarnessResult<usize> {
        let conn = self.conn()?;
        let count: Option<i64> = conn
            .query_row(
                "SELECT COUNT(*) FROM image_vectors WHERE owner = ?1 AND model_id = ?2",
                params![owner, model_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        Ok(usize::try_from(count.unwrap_or(0)).unwrap_or(0))
    }

    pub fn stale(&self, owner: &str, model_id: &str) -> HarnessResult<usize> {
        let conn = self.conn()?;
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM image_vectors WHERE owner = ?1 AND model_id <> ?2",
                params![owner, model_id],
                |row| row.get(0),
            )
            .map_err(storage)?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    pub fn search(
        &self,
        owner: &str,
        model_id: &str,
        query: &[f32],
        top_k: usize,
    ) -> HarnessResult<Vec<ImageHit>> {
        let top_k = top_k.clamp(1, MAX_TOP_K);
        let conn = self.conn()?;
        let mut statement = conn
            .prepare(
                "SELECT id, source, sha256, width, height, vector, indexed_at
                 FROM image_vectors WHERE owner = ?1 AND model_id = ?2 ORDER BY id",
            )
            .map_err(storage)?;
        let rows = statement
            .query_map(params![owner, model_id], |row| {
                Ok((
                    ImageHit {
                        id: row.get(0)?,
                        source: row.get(1)?,
                        sha256: row.get(2)?,
                        width: clamp_u32(row.get(3)?),
                        height: clamp_u32(row.get(4)?),
                        score: 0.0,
                        indexed_at: row.get(6)?,
                    },
                    row.get::<_, Vec<u8>>(5)?,
                ))
            })
            .map_err(storage)?;
        let mut hits = Vec::new();
        let mut vectors = Vec::new();
        for row in rows {
            let (hit, blob) = row.map_err(storage)?;
            if let Some(vector) = decode_vector(&blob) {
                hits.push(hit);
                vectors.push(vector);
            }
        }
        Ok(rank(query, vectors, top_k)
            .into_iter()
            .filter_map(|(index, score)| {
                hits.get(index)
                    .cloned()
                    .map(|hit| ImageHit { score, ..hit })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(owner: &str, id: &str) -> ImageEntry {
        ImageEntry {
            owner: owner.into(),
            id: id.into(),
            source: format!("{id}.png"),
            sha256: "0".repeat(64),
            width: 4,
            height: 2,
        }
    }

    #[test]
    fn vectors_round_trip_and_cosine_handles_edges() {
        let vector = vec![0.25_f32, -1.5, 3.0];
        assert_eq!(decode_vector(&encode_vector(&vector)), Some(vector));
        assert_eq!(decode_vector(&[1, 2, 3]), None);
        assert_eq!(cosine(&[1.0, 0.0], &[1.0]), None);
        assert_eq!(cosine(&[0.0, 0.0], &[1.0, 0.0]), None);
        let same = cosine(&[2.0, 0.0], &[5.0, 0.0]).expect("score");
        assert!((same - 1.0).abs() < 1e-6);
    }

    #[test]
    fn rank_orders_by_score_and_skips_mismatched_dimensions() {
        let ranked = rank(
            &[1.0, 0.0],
            vec![vec![0.0, 1.0], vec![1.0, 0.1], vec![1.0], vec![-1.0, 0.0]],
            2,
        );
        assert_eq!(
            ranked.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            vec![1, 0]
        );
    }

    #[test]
    fn search_is_scoped_by_owner_and_model() {
        let dir = tempfile::tempdir().expect("tempdir");
        let index = ImageIndex::open_in(dir.path()).expect("open");
        index
            .upsert(&entry("a", "red"), "m:2", &[1.0, 0.0])
            .expect("red");
        index
            .upsert(&entry("a", "blue"), "m:2", &[0.0, 1.0])
            .expect("blue");
        index
            .upsert(&entry("b", "other"), "m:2", &[1.0, 0.0])
            .expect("other");
        index
            .upsert(&entry("a", "old"), "old:2", &[1.0, 0.0])
            .expect("old");
        let hits = index.search("a", "m:2", &[0.9, 0.1], 10).expect("search");
        assert_eq!(
            hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["red", "blue"]
        );
        assert!(hits[0].score > hits[1].score);
        assert_eq!(index.count("a", "m:2").expect("count"), 2);
        assert_eq!(index.stale("a", "m:2").expect("stale"), 1);
        index
            .upsert(&entry("a", "red"), "m:2", &[0.0, 1.0])
            .expect("replace");
        let replaced = index.search("a", "m:2", &[1.0, 0.0], 1).expect("search");
        assert_eq!(replaced.len(), 1);
        assert_eq!(index.remove("a", "red").expect("remove"), 1);
        assert_eq!(index.count("a", "m:2").expect("count"), 1);
    }

    #[test]
    fn invalid_entries_are_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let index = ImageIndex::open_in(dir.path()).expect("open");
        assert!(index.upsert(&entry("a", ""), "m", &[1.0]).is_err());
        assert!(index.upsert(&entry("a", "x"), "m", &[]).is_err());
        assert!(index.upsert(&entry("a", "x"), "m", &[f32::NAN]).is_err());
        let mut long = entry("a", "x");
        long.source = "s".repeat(MAX_SOURCE_LEN + 1);
        assert!(index.upsert(&long, "m", &[1.0]).is_err());
    }
}
