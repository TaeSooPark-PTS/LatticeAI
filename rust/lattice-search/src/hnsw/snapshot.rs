use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, MAIN_DB};
use sha2::{Digest, Sha256};

use super::graph::{NativeHnswGraph, MAX_LEVEL};
use super::links::layer_cap;

pub const SNAPSHOT_MAGIC: &[u8; 8] = b"LATHNSW1";
pub const SNAPSHOT_VERSION: u32 = 1;
pub const SNAPSHOT_ENV: &str = "LATTICEAI_HNSW_SNAPSHOT";
const NO_ENTRY: u64 = u64::MAX;
const CHECKSUM_LEN: usize = 32;
const HEADER_LEN: u64 = 8 + 4 + 4 + 8 + 4 + 8;
const IO_BUFFER: usize = 64 * 1024;
const VECTOR_CHUNK: usize = 256;
const SAVEPOINT: &str = "lattice_hnsw_snapshot_save";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotError(pub String);

impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "hnsw snapshot: {}", self.0)
    }
}

impl std::error::Error for SnapshotError {}

impl From<rusqlite::Error> for SnapshotError {
    fn from(err: rusqlite::Error) -> Self {
        SnapshotError(format!("sqlite: {err}"))
    }
}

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

struct HashingWriter<W: Write> {
    inner: W,
    hasher: Sha256,
    written: u64,
}

impl<W: Write> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            written: 0,
        }
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), SnapshotError> {
        self.inner
            .write_all(bytes)
            .map_err(|err| SnapshotError(format!("write failed: {err}")))?;
        self.hasher.update(bytes);
        self.written = self.written.saturating_add(bytes.len() as u64);
        Ok(())
    }

    fn put_u32(&mut self, value: u32) -> Result<(), SnapshotError> {
        self.write_bytes(&value.to_le_bytes())
    }

    fn put_u64(&mut self, value: u64) -> Result<(), SnapshotError> {
        self.write_bytes(&value.to_le_bytes())
    }

    fn put_str(&mut self, value: &str) -> Result<(), SnapshotError> {
        self.put_u32(value.len() as u32)?;
        self.write_bytes(value.as_bytes())
    }

    fn put_f32s(&mut self, values: &[f32]) -> Result<(), SnapshotError> {
        let mut buf = [0u8; VECTOR_CHUNK * 4];
        for chunk in values.chunks(VECTOR_CHUNK) {
            for (cell, value) in buf.as_chunks_mut::<4>().0.iter_mut().zip(chunk) {
                *cell = value.to_le_bytes();
            }
            self.write_bytes(&buf[..chunk.len() * 4])?;
        }
        Ok(())
    }

    fn put_u32s(&mut self, values: &[u32]) -> Result<(), SnapshotError> {
        let mut buf = [0u8; VECTOR_CHUNK * 4];
        for chunk in values.chunks(VECTOR_CHUNK) {
            for (cell, value) in buf.as_chunks_mut::<4>().0.iter_mut().zip(chunk) {
                *cell = value.to_le_bytes();
            }
            self.write_bytes(&buf[..chunk.len() * 4])?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<u64, SnapshotError> {
        let digest = self.hasher.finalize();
        self.inner
            .write_all(&digest)
            .map_err(|err| SnapshotError(format!("checksum write failed: {err}")))?;
        self.inner
            .flush()
            .map_err(|err| SnapshotError(format!("flush failed: {err}")))?;
        Ok(self.written.saturating_add(digest.len() as u64))
    }
}

pub fn encoded_len(graph: &NativeHnswGraph) -> u64 {
    let per_vector = (graph.dim as u64) * 4;
    let mut total = HEADER_LEN + CHECKSUM_LEN as u64;
    for (slot, node) in graph.meta.iter().enumerate() {
        total += 8 + node.item_id.len() as u64 + node.text_hash.len() as u64 + 2 + per_vector;
        for layer in 0..graph.level_count(slot) {
            total += 4 + 4 * graph.neighbors(slot, layer).len() as u64;
        }
    }
    total
}

pub fn encode_to_writer<W: Write>(
    graph: &NativeHnswGraph,
    writer: W,
) -> Result<u64, SnapshotError> {
    let mut out = HashingWriter::new(writer);
    out.write_bytes(SNAPSHOT_MAGIC)?;
    out.put_u32(SNAPSHOT_VERSION)?;
    out.put_u32(graph.dim as u32)?;
    out.put_u64(graph.meta.len() as u64)?;
    out.put_u32(graph.max_level as u32)?;
    out.put_u64(graph.entry.map_or(NO_ENTRY, |slot| slot as u64))?;
    for (slot, node) in graph.meta.iter().enumerate() {
        let levels = graph.level_count(slot);
        out.put_str(&node.item_id)?;
        out.put_str(&node.text_hash)?;
        out.write_bytes(&[u8::from(node.deleted), levels as u8])?;
        out.put_f32s(&graph.vector_cow(slot))?;
        for layer in 0..levels {
            let neighbors = graph.neighbors(slot, layer);
            out.put_u32(neighbors.len() as u32)?;
            out.put_u32s(neighbors)?;
        }
    }
    out.finish()
}

pub fn encode_file_streaming(graph: &NativeHnswGraph, path: &Path) -> Result<u64, SnapshotError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| SnapshotError(format!("mkdir {}: {err}", parent.display())))?;
        }
    }
    let tmp = path.with_extension("snap.tmp");
    let file = File::create(&tmp)
        .map_err(|err| SnapshotError(format!("create {}: {err}", tmp.display())))?;
    let written = encode_to_writer(graph, BufWriter::with_capacity(IO_BUFFER, file))?;
    fs::rename(&tmp, path)
        .map_err(|err| SnapshotError(format!("rename {}: {err}", path.display())))?;
    Ok(written)
}

pub fn encode(graph: &NativeHnswGraph) -> Vec<u8> {
    let mut out = Vec::with_capacity(usize::try_from(encoded_len(graph)).unwrap_or(0));
    let _ = encode_to_writer(graph, &mut out);
    out
}

struct HashingReader<R: Read> {
    inner: R,
    hasher: Sha256,
    remaining: u64,
}

impl<R: Read> HashingReader<R> {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), SnapshotError> {
        if buf.len() as u64 > self.remaining {
            return fail("truncated payload");
        }
        self.inner
            .read_exact(buf)
            .map_err(|_| SnapshotError("truncated payload".into()))?;
        self.hasher.update(&*buf);
        self.remaining -= buf.len() as u64;
        Ok(())
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], SnapshotError> {
        let mut buf = [0u8; N];
        self.fill(&mut buf)?;
        Ok(buf)
    }

    fn u8(&mut self) -> Result<u8, SnapshotError> {
        Ok(self.array::<1>()?[0])
    }

    fn u32(&mut self) -> Result<u32, SnapshotError> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Result<u64, SnapshotError> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    fn string(&mut self) -> Result<String, SnapshotError> {
        let len = self.u32()? as usize;
        if len as u64 > self.remaining {
            return fail("truncated payload");
        }
        let mut raw = vec![0u8; len];
        self.fill(&mut raw)?;
        String::from_utf8(raw).map_err(|_| SnapshotError("non-utf8 id".into()))
    }

    fn drain(&mut self) -> Result<(), SnapshotError> {
        let mut buf = vec![0u8; IO_BUFFER];
        while self.remaining > 0 {
            let step = self.remaining.min(IO_BUFFER as u64) as usize;
            self.fill(&mut buf[..step])?;
        }
        Ok(())
    }

    fn verify_checksum(&mut self) -> Result<(), SnapshotError> {
        let mut stored = [0u8; CHECKSUM_LEN];
        self.inner
            .read_exact(&mut stored)
            .map_err(|_| SnapshotError("truncated payload".into()))?;
        let digest = self.hasher.finalize_reset();
        if digest.as_slice() != stored {
            return fail("checksum mismatch");
        }
        Ok(())
    }
}

fn read_body<R: Read>(
    reader: &mut HashingReader<R>,
    body_len: u64,
) -> Result<NativeHnswGraph, SnapshotError> {
    if reader.u32()? != SNAPSHOT_VERSION {
        return fail("unsupported version");
    }
    let dim = reader.u32()? as usize;
    let count = reader.u64()?;
    let max_level = reader.u32()? as usize;
    let entry_raw = reader.u64()?;
    if max_level > MAX_LEVEL || count > body_len {
        return fail("header out of range");
    }
    let count = count as usize;
    let vector_bytes = dim.checked_mul(4).filter(|bytes| {
        (*bytes as u64)
            .checked_mul(count as u64)
            .is_some_and(|total| total <= body_len)
    });
    let Some(vector_bytes) = vector_bytes else {
        return fail("header out of range");
    };
    let mut graph = NativeHnswGraph::with_capacity(dim, count);
    let mut raw = vec![0u8; vector_bytes];
    let mut neighbors: Vec<u32> = Vec::new();
    let mut floats: Vec<f32> = Vec::with_capacity(dim);
    for _ in 0..count {
        let item_id = reader.string()?;
        let text_hash = reader.string()?;
        let deleted = reader.u8()? != 0;
        let level_count = reader.u8()? as usize;
        if level_count == 0 || level_count > MAX_LEVEL + 1 {
            return fail("node level out of range");
        }
        reader.fill(&mut raw)?;
        floats.clear();
        floats.extend(
            raw.as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c)),
        );
        graph.restore_vector(&floats);
        let slot = graph.push_restored(item_id, text_hash, deleted, level_count - 1);
        for layer in 0..level_count {
            let len = reader.u32()? as usize;
            if len > layer_cap(layer) {
                return fail("neighbor list over capacity");
            }
            neighbors.clear();
            for _ in 0..len {
                let neighbor = reader.u32()?;
                if neighbor as usize >= count {
                    return fail("neighbor out of range");
                }
                neighbors.push(neighbor);
            }
            if !graph.restore_links(slot, layer, &neighbors) {
                return fail("neighbor list over capacity");
            }
        }
    }
    if reader.remaining != 0 {
        return fail("trailing bytes");
    }
    let entry = match entry_raw {
        NO_ENTRY => None,
        raw if raw < count as u64 => Some(raw as usize),
        _ => return fail("entry out of range"),
    };
    graph.restore_entry(entry, max_level);
    Ok(graph)
}

pub fn decode_from_reader<R: Read>(
    inner: R,
    total_len: u64,
) -> Result<NativeHnswGraph, SnapshotError> {
    if total_len < (SNAPSHOT_MAGIC.len() + CHECKSUM_LEN) as u64 {
        return fail("bad magic");
    }
    let body_len = total_len - CHECKSUM_LEN as u64;
    let mut reader = HashingReader {
        inner,
        hasher: Sha256::new(),
        remaining: body_len,
    };
    let magic: [u8; 8] = reader.array()?;
    if &magic != SNAPSHOT_MAGIC {
        return fail("bad magic");
    }
    let parsed = read_body(&mut reader, body_len);
    if parsed.is_err() {
        reader.drain()?;
    }
    reader.verify_checksum()?;
    parsed
}

pub fn decode(bytes: &[u8]) -> Result<NativeHnswGraph, SnapshotError> {
    decode_from_reader(bytes, bytes.len() as u64)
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

pub fn decode_stored_snapshot(
    conn: &Connection,
    rowid: i64,
) -> Result<NativeHnswGraph, SnapshotError> {
    let blob = conn.blob_open(MAIN_DB, "hnsw_snapshots", "payload_blob", rowid, true)?;
    let Ok(total) = u64::try_from(blob.size()) else {
        return fail("bad magic");
    };
    decode_from_reader(BufReader::with_capacity(IO_BUFFER, blob), total)
}

pub fn load_snapshot(
    conn: &Connection,
    model_id: &str,
    dim: usize,
) -> Result<Option<StoredSnapshot>, SnapshotError> {
    if let Some(path) = conn.path().filter(|p| !p.is_empty()) {
        if let Some(stored) = super::external::load(Path::new(path), model_id, dim)? {
            return Ok(Some(stored));
        }
    }
    if !snapshot_table_exists(conn)? {
        return Ok(None);
    }
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT watermark, rowid FROM hnsw_snapshots WHERE snapshot_key = ?1",
            [snapshot_key(model_id, dim)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((watermark, rowid)) = row else {
        return Ok(None);
    };
    let graph = decode_stored_snapshot(conn, rowid)?;
    if graph.dim != dim {
        return fail("dimension mismatch");
    }
    Ok(Some(StoredSnapshot { watermark, graph }))
}

fn write_snapshot_row(
    conn: &Connection,
    workspace_id: &str,
    model_id: &str,
    watermark: &str,
    graph: &NativeHnswGraph,
) -> Result<(), SnapshotError> {
    let expected = encoded_len(graph);
    let Ok(blob_len) = i64::try_from(expected) else {
        return fail("snapshot too large");
    };
    let key = snapshot_key(model_id, graph.dim);
    conn.execute(
        "INSERT INTO hnsw_snapshots
            (snapshot_key, workspace_id, model_id, dimension, watermark, node_count,
             payload_blob, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, zeroblob(?7), strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(snapshot_key) DO UPDATE SET
            workspace_id = excluded.workspace_id,
            watermark = excluded.watermark,
            node_count = excluded.node_count,
            payload_blob = excluded.payload_blob,
            updated_at = excluded.updated_at",
        rusqlite::params![
            key,
            workspace_id,
            model_id,
            graph.dim as i64,
            watermark,
            graph.active_len() as i64,
            blob_len,
        ],
    )?;
    let rowid: i64 = conn.query_row(
        "SELECT rowid FROM hnsw_snapshots WHERE snapshot_key = ?1",
        [&key],
        |row| row.get(0),
    )?;
    let mut blob = conn.blob_open(MAIN_DB, "hnsw_snapshots", "payload_blob", rowid, false)?;
    let written = encode_to_writer(graph, BufWriter::with_capacity(IO_BUFFER, &mut blob))?;
    blob.close()?;
    if written != expected {
        return fail("encoded length mismatch");
    }
    Ok(())
}

pub fn save_snapshot(
    conn: &Connection,
    workspace_id: &str,
    model_id: &str,
    watermark: &str,
    graph: &NativeHnswGraph,
) -> Result<bool, SnapshotError> {
    if !snapshot_table_exists(conn)? {
        return Ok(false);
    }
    conn.execute_batch(&format!("SAVEPOINT {SAVEPOINT}"))?;
    match write_snapshot_row(conn, workspace_id, model_id, watermark, graph) {
        Ok(()) => {
            conn.execute_batch(&format!("RELEASE {SAVEPOINT}"))?;
            Ok(true)
        }
        Err(err) => {
            let _ = conn.execute_batch(&format!("ROLLBACK TO {SAVEPOINT}; RELEASE {SAVEPOINT}"));
            Err(err)
        }
    }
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

        let dir = tempfile::tempdir().expect("tempdir");
        let file_path = dir.path().join("graph.hnsw");
        let written = encode_file_streaming(&graph, &file_path).expect("stream write");
        assert_eq!(written as usize, bytes.len());
        let file_bytes = fs::read(&file_path).expect("read");
        assert_eq!(file_bytes, bytes);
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
        conn.execute_batch(lattice_base::store::schema_v15::V15_SCHEMA_SQL)
            .unwrap();
        assert!(save_snapshot(&conn, "default", "m", "1|a|1", &graph).unwrap());
        assert!(save_snapshot(&conn, "default", "m", "2|b|3", &graph).unwrap());
        let stored = load_snapshot(&conn, "m", 3).unwrap().expect("stored");
        assert_eq!(stored.watermark, "2|b|3");
        assert_eq!(stored.graph.active_len(), graph.active_len());
        assert!(load_snapshot(&conn, "m", 4).unwrap().is_none());
        assert_eq!(watermark_token(&(3, "t".into(), 9)), "3|t|9");
    }

    #[test]
    fn encoded_len_predicts_the_exact_payload_size() {
        for graph in [NativeHnswGraph::new(5), sample(), sample().compacted()] {
            assert_eq!(encoded_len(&graph), encode(&graph).len() as u64);
        }
    }

    #[test]
    fn streamed_sqlite_payload_matches_the_in_memory_encoding() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(lattice_base::store::schema_v15::V15_SCHEMA_SQL)
            .unwrap();
        let graph = sample();
        assert!(save_snapshot(&conn, "default", "m", "1|a|1", &graph).unwrap());
        let (rowid, payload): (i64, Vec<u8>) = conn
            .query_row(
                "SELECT rowid, payload_blob FROM hnsw_snapshots WHERE snapshot_key = 'm#3'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(payload, encode(&graph));
        let restored = decode_stored_snapshot(&conn, rowid).unwrap();
        assert_eq!(encode(&restored), payload);
        let smaller = NativeHnswGraph::new(3);
        assert!(save_snapshot(&conn, "default", "m", "2|b|2", &smaller).unwrap());
        let stored = load_snapshot(&conn, "m", 3).unwrap().expect("stored");
        assert_eq!(stored.graph.slot_count(), 0);
        assert_eq!(stored.watermark, "2|b|2");
    }

    #[test]
    fn saving_inside_an_open_transaction_uses_a_savepoint() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(lattice_base::store::schema_v15::V15_SCHEMA_SQL)
            .unwrap();
        conn.execute_batch("BEGIN").unwrap();
        assert!(save_snapshot(&conn, "default", "m", "1|a|1", &sample()).unwrap());
        conn.execute_batch("ROLLBACK").unwrap();
        assert!(load_snapshot(&conn, "m", 3).unwrap().is_none());
    }

    #[test]
    fn a_failed_streaming_write_leaves_the_previous_snapshot() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(lattice_base::store::schema_v15::V15_SCHEMA_SQL)
            .unwrap();
        let graph = sample();
        assert!(save_snapshot(&conn, "default", "m", "1|a|1", &graph).unwrap());
        conn.execute_batch(
            "CREATE TRIGGER refuse_blob BEFORE UPDATE ON hnsw_snapshots
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();
        let err = save_snapshot(&conn, "default", "m", "2|b|2", &graph).unwrap_err();
        assert!(err.0.contains("refused"), "{err}");
        assert!(conn.is_autocommit());
        let stored = load_snapshot(&conn, "m", 3).unwrap().expect("kept");
        assert_eq!(stored.watermark, "1|a|1");
        assert_eq!(encode(&stored.graph), encode(&graph));
    }

    #[test]
    fn over_capacity_and_out_of_range_links_are_rejected_with_a_valid_checksum() {
        let mut graph = NativeHnswGraph::new(2);
        graph.upsert("a".into(), "h".into(), &[1.0, 0.0]);
        let mut body = encode(&graph);
        body.truncate(body.len() - CHECKSUM_LEN);
        let links_at = body.len() - 4;
        body[links_at..].copy_from_slice(&(layer_cap(0) as u32 + 1).to_le_bytes());
        let digest = Sha256::digest(&body);
        body.extend_from_slice(&digest);
        assert_eq!(
            decode(&body).err().unwrap().0,
            "neighbor list over capacity"
        );
        assert_eq!(
            decode(&body[..body.len() - 1]).err().unwrap().0,
            "checksum mismatch"
        );
    }
}
