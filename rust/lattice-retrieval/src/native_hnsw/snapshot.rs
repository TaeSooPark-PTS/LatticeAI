use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use super::graph::{GraphNode, NativeHnswGraph, MAX_LEVEL};

pub const SNAPSHOT_MAGIC: &[u8; 8] = b"LATHNSW1";
pub const SNAPSHOT_VERSION: u32 = 1;
pub const SNAPSHOT_ENV: &str = "LATTICEAI_HNSW_SNAPSHOT";
const NO_ENTRY: u64 = u64::MAX;
const CHECKSUM_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotError(pub String);

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "hnsw snapshot: {}", self.0)
    }
}

impl std::error::Error for SnapshotError {}

fn fail<T>(detail: &str) -> Result<T, SnapshotError> {
    Err(SnapshotError(detail.to_string()))
}

pub fn snapshots_enabled() -> bool {
    !std::env::var(SNAPSHOT_ENV).is_ok_and(|raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        )
    })
}

pub fn snapshot_key(model_id: &str, dim: usize) -> String {
    format!("{model_id}#{dim}")
}

pub fn watermark_token(watermark: &(i64, String, i64)) -> String {
    format!("{}|{}|{}", watermark.0, watermark.1, watermark.2)
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, value: &str) {
    put_u32(out, value.len() as u32);
    out.extend_from_slice(value.as_bytes());
}

pub fn encode(graph: &NativeHnswGraph) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + graph.nodes.len() * (graph.dim * 4 + 160));
    out.extend_from_slice(SNAPSHOT_MAGIC);
    put_u32(&mut out, SNAPSHOT_VERSION);
    put_u32(&mut out, graph.dim as u32);
    put_u64(&mut out, graph.nodes.len() as u64);
    put_u32(&mut out, graph.max_level as u32);
    put_u64(&mut out, graph.entry.map_or(NO_ENTRY, |slot| slot as u64));
    for node in &graph.nodes {
        put_str(&mut out, &node.item_id);
        put_str(&mut out, &node.text_hash);
        out.push(u8::from(node.deleted));
        out.push(node.layers.len() as u8);
        for value in &node.unit_vec {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for layer in &node.layers {
            put_u32(&mut out, layer.len() as u32);
            for neighbor in layer {
                put_u32(&mut out, *neighbor as u32);
            }
        }
    }
    let digest = Sha256::digest(&out);
    out.extend_from_slice(&digest);
    out
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], SnapshotError> {
        let end = self
            .at
            .checked_add(len)
            .filter(|end| *end <= self.bytes.len());
        let Some(end) = end else {
            return fail("truncated payload");
        };
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn u8(&mut self) -> Result<u8, SnapshotError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<u32, SnapshotError> {
        let raw = self.take(4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn u64(&mut self) -> Result<u64, SnapshotError> {
        let raw = self.take(8)?;
        let mut buf = [0u8; 8];
        buf.copy_from_slice(raw);
        Ok(u64::from_le_bytes(buf))
    }

    fn string(&mut self) -> Result<String, SnapshotError> {
        let len = self.u32()? as usize;
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| SnapshotError("non-utf8 id".into()))
    }
}

pub fn decode(bytes: &[u8]) -> Result<NativeHnswGraph, SnapshotError> {
    if bytes.len() < SNAPSHOT_MAGIC.len() + CHECKSUM_LEN || &bytes[..8] != SNAPSHOT_MAGIC {
        return fail("bad magic");
    }
    let (body, checksum) = bytes.split_at(bytes.len() - CHECKSUM_LEN);
    if Sha256::digest(body).as_slice() != checksum {
        return fail("checksum mismatch");
    }
    let mut reader = Reader { bytes: body, at: 8 };
    if reader.u32()? != SNAPSHOT_VERSION {
        return fail("unsupported version");
    }
    let dim = reader.u32()? as usize;
    let count = reader.u64()? as usize;
    let max_level = reader.u32()? as usize;
    let entry_raw = reader.u64()?;
    if max_level > MAX_LEVEL || count > body.len() {
        return fail("header out of range");
    }
    let mut nodes = Vec::with_capacity(count);
    let mut by_id = HashMap::with_capacity(count);
    let mut deleted_slots = 0usize;
    for slot in 0..count {
        let item_id = reader.string()?;
        let text_hash = reader.string()?;
        let deleted = reader.u8()? != 0;
        let level_count = reader.u8()? as usize;
        if level_count == 0 || level_count > MAX_LEVEL + 1 {
            return fail("node level out of range");
        }
        let raw = reader.take(dim * 4)?;
        let unit_vec = raw
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        let mut layers = Vec::with_capacity(level_count);
        for _ in 0..level_count {
            let len = reader.u32()? as usize;
            let mut layer = Vec::with_capacity(len.min(256));
            for _ in 0..len {
                let neighbor = reader.u32()? as usize;
                if neighbor >= count {
                    return fail("neighbor out of range");
                }
                layer.push(neighbor);
            }
            layers.push(layer);
        }
        if deleted {
            deleted_slots += 1;
        } else {
            by_id.insert(item_id.clone(), slot);
        }
        nodes.push(GraphNode {
            item_id,
            text_hash,
            unit_vec,
            layers,
            deleted,
        });
    }
    if reader.at != body.len() {
        return fail("trailing bytes");
    }
    let entry = match entry_raw {
        NO_ENTRY => None,
        raw if (raw as usize) < count => Some(raw as usize),
        _ => return fail("entry out of range"),
    };
    Ok(NativeHnswGraph {
        dim,
        nodes,
        by_id,
        deleted_slots,
        entry,
        max_level,
    })
}

pub fn snapshot_table_exists(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='hnsw_snapshots'",
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
}

pub struct StoredSnapshot {
    pub watermark: String,
    pub graph: NativeHnswGraph,
}

pub fn load_snapshot(
    conn: &Connection,
    model_id: &str,
    dim: usize,
) -> Result<Option<StoredSnapshot>, SnapshotError> {
    let sql_err = |e: rusqlite::Error| SnapshotError(e.to_string());
    if !snapshot_table_exists(conn).map_err(sql_err)? {
        return Ok(None);
    }
    let row: Option<(String, Vec<u8>)> = conn
        .query_row(
            "SELECT watermark, payload_blob FROM hnsw_snapshots WHERE snapshot_key = ?1",
            [snapshot_key(model_id, dim)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(sql_err)?;
    let Some((watermark, payload)) = row else {
        return Ok(None);
    };
    let graph = decode(&payload)?;
    if graph.dim != dim {
        return fail("dimension mismatch");
    }
    Ok(Some(StoredSnapshot { watermark, graph }))
}

pub fn save_snapshot(
    conn: &Connection,
    workspace_id: &str,
    model_id: &str,
    watermark: &str,
    graph: &NativeHnswGraph,
) -> rusqlite::Result<bool> {
    if !snapshot_table_exists(conn)? {
        return Ok(false);
    }
    conn.execute(
        "INSERT INTO hnsw_snapshots
            (snapshot_key, workspace_id, model_id, dimension, watermark, node_count,
             payload_blob, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(snapshot_key) DO UPDATE SET
            workspace_id = excluded.workspace_id,
            watermark = excluded.watermark,
            node_count = excluded.node_count,
            payload_blob = excluded.payload_blob,
            updated_at = excluded.updated_at",
        rusqlite::params![
            snapshot_key(model_id, graph.dim),
            workspace_id,
            model_id,
            graph.dim as i64,
            watermark,
            graph.active_len() as i64,
            encode(graph),
        ],
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> NativeHnswGraph {
        let mut graph = NativeHnswGraph::new(3);
        for i in 0..60 {
            let x = (i as f32 * 0.21).sin();
            let y = (i as f32 * 0.13).cos();
            graph.upsert(format!("n{i}"), format!("h{i}"), &[x, y, 0.5]);
        }
        graph.remove_missing(&(1..60).map(|i| format!("n{i}")).collect());
        graph
    }

    #[test]
    fn encode_decode_round_trips_the_whole_graph() {
        let graph = sample();
        let bytes = encode(&graph);
        assert_eq!(&bytes[..8], SNAPSHOT_MAGIC);
        let restored = decode(&bytes).expect("decode");
        assert_eq!(restored.active_len(), graph.active_len());
        assert_eq!(restored.slot_count(), graph.slot_count());
        assert_eq!(restored.max_level(), graph.max_level());
        let q = [0.3, 0.9, 0.5];
        assert_eq!(restored.query(&q, 5), graph.query(&q, 5));
        assert_eq!(encode(&restored), bytes);
    }

    #[test]
    fn corrupted_truncated_and_foreign_payloads_are_rejected() {
        let mut bytes = encode(&sample());
        let mid = bytes.len() / 2;
        bytes[mid] ^= 0xFF;
        assert_eq!(decode(&bytes).err().unwrap().0, "checksum mismatch");
        assert_eq!(decode(b"NOTHNSW!").err().unwrap().0, "bad magic");
        let empty = encode(&NativeHnswGraph::new(2));
        let restored = decode(&empty).expect("empty graph");
        assert!(restored.query(&[1.0, 0.0], 3).is_empty());
        let mut forged = empty[..empty.len() - CHECKSUM_LEN].to_vec();
        forged.push(7);
        let digest = Sha256::digest(&forged);
        forged.extend_from_slice(&digest);
        assert_eq!(decode(&forged).err().unwrap().0, "trailing bytes");
        assert!(SnapshotError("x".into()).to_string().contains('x'));
    }

    #[test]
    fn store_round_trip_is_keyed_by_model_and_dimension() {
        let conn = Connection::open_in_memory().unwrap();
        let graph = sample();
        assert!(!save_snapshot(&conn, "default", "m", "1|a|1", &graph).unwrap());
        assert!(load_snapshot(&conn, "m", 3).unwrap().is_none());
        conn.execute_batch(lattice_core::graph_write::schema_v15::V15_SCHEMA_SQL)
            .unwrap();
        assert!(save_snapshot(&conn, "default", "m", "1|a|1", &graph).unwrap());
        assert!(save_snapshot(&conn, "default", "m", "2|b|3", &graph).unwrap());
        let stored = load_snapshot(&conn, "m", 3).unwrap().expect("stored");
        assert_eq!(stored.watermark, "2|b|3");
        assert_eq!(stored.graph.active_len(), graph.active_len());
        assert!(load_snapshot(&conn, "m", 4).unwrap().is_none());
        assert_eq!(watermark_token(&(3, "t".into(), 9)), "3|t|9");
    }
}
