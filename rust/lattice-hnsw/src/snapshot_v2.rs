use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::arena::{LayerAdjacency, VectorArena, VectorPrecision};
use super::snapshot::SnapshotError;

pub const SNAPSHOT_V2_MAGIC: &[u8; 8] = b"LATHNSW2";
pub const SNAPSHOT_V2_VERSION: u32 = 2;
pub const PAGE_ALIGN_BYTES: usize = 4096;

#[derive(Debug, Clone)]
pub struct SnapshotV2Header {
    pub dim: u32,
    pub node_count: u32,
    pub layer_count: u32,
    pub precision: VectorPrecision,
    pub vectors_offset: u64,
    pub vectors_len: u64,
    pub csr_offset: u64,
    pub csr_len: u64,
}

#[derive(Debug, Clone)]
pub struct SnapshotV2Data {
    pub header: SnapshotV2Header,
    pub arena: VectorArena,
    pub layers: Vec<LayerAdjacency>,
}

fn precision_tag(precision: VectorPrecision) -> u8 {
    match precision {
        VectorPrecision::F32 => 0,
        VectorPrecision::F16 => 1,
        VectorPrecision::I8 => 2,
    }
}

fn parse_precision_tag(tag: u8) -> Result<VectorPrecision, SnapshotError> {
    match tag {
        0 => Ok(VectorPrecision::F32),
        1 => Ok(VectorPrecision::F16),
        2 => Ok(VectorPrecision::I8),
        _ => Err(SnapshotError(format!("unknown vector precision tag {tag}"))),
    }
}

fn align_up(value: u64, align: u64) -> u64 {
    value.div_ceil(align).saturating_mul(align)
}

pub fn write_v2_file(
    path: &Path,
    dim: usize,
    rows: &[Vec<f32>],
    precision: VectorPrecision,
    layers: &[LayerAdjacency],
) -> Result<u64, SnapshotError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| SnapshotError(format!("mkdir {}: {e}", parent.display())))?;
        }
    }
    let mut vec_buf = Vec::new();
    match precision {
        VectorPrecision::F32 => {
            for row in rows {
                for i in 0..dim {
                    let v = row.get(i).copied().unwrap_or(0.0);
                    vec_buf.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        VectorPrecision::F16 => {
            for row in rows {
                for i in 0..dim {
                    let bits = super::arena::f32_to_f16_bits(row.get(i).copied().unwrap_or(0.0));
                    vec_buf.extend_from_slice(&bits.to_le_bytes());
                }
            }
        }
        VectorPrecision::I8 => {
            let mut scales = Vec::with_capacity(rows.len());
            for row in rows {
                let max_abs = row
                    .iter()
                    .take(dim)
                    .fold(0.0f32, |acc, &v| acc.max(v.abs()));
                let scale = if max_abs > 0.0 { max_abs / 127.0 } else { 1.0 };
                scales.push(scale);
            }
            for scale in &scales {
                vec_buf.extend_from_slice(&scale.to_le_bytes());
            }
            for (row, &scale) in rows.iter().zip(scales.iter()) {
                let inv = 1.0 / scale;
                for i in 0..dim {
                    let v = row.get(i).copied().unwrap_or(0.0);
                    let q = (v * inv).round().clamp(-127.0, 127.0) as i8;
                    vec_buf.push(q as u8);
                }
            }
        }
    }

    let mut csr_buf = Vec::new();
    for layer in layers {
        let offsets = layer.offsets();
        let neighbors = layer.flat_neighbors();
        csr_buf.extend_from_slice(&(offsets.len() as u32).to_le_bytes());
        csr_buf.extend_from_slice(&(neighbors.len() as u32).to_le_bytes());
        for &o in offsets {
            csr_buf.extend_from_slice(&o.to_le_bytes());
        }
        for &n in neighbors {
            csr_buf.extend_from_slice(&n.to_le_bytes());
        }
    }

    let vectors_offset = PAGE_ALIGN_BYTES as u64;
    let vectors_len = vec_buf.len() as u64;
    let csr_offset = align_up(
        vectors_offset.saturating_add(vectors_len),
        PAGE_ALIGN_BYTES as u64,
    );
    let csr_len = csr_buf.len() as u64;

    let mut header = vec![0u8; PAGE_ALIGN_BYTES];
    header[0..8].copy_from_slice(SNAPSHOT_V2_MAGIC);
    header[8..12].copy_from_slice(&SNAPSHOT_V2_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&(dim as u32).to_le_bytes());
    header[16..20].copy_from_slice(&(rows.len() as u32).to_le_bytes());
    header[20..24].copy_from_slice(&(layers.len() as u32).to_le_bytes());
    header[24] = precision_tag(precision);
    header[32..40].copy_from_slice(&vectors_offset.to_le_bytes());
    header[40..48].copy_from_slice(&vectors_len.to_le_bytes());
    header[48..56].copy_from_slice(&csr_offset.to_le_bytes());
    header[56..64].copy_from_slice(&csr_len.to_le_bytes());

    let tmp = path.with_extension("v2.tmp");
    let file =
        File::create(&tmp).map_err(|e| SnapshotError(format!("create {}: {e}", tmp.display())))?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();

    let mut emit = |slice: &[u8]| -> Result<(), SnapshotError> {
        writer
            .write_all(slice)
            .map_err(|e| SnapshotError(format!("write failed: {e}")))?;
        hasher.update(slice);
        Ok(())
    };

    emit(&header)?;
    emit(&vec_buf)?;
    let pad_len = csr_offset.saturating_sub(vectors_offset.saturating_add(vectors_len)) as usize;
    if pad_len > 0 {
        let zeros = vec![0u8; pad_len];
        emit(&zeros)?;
    }
    emit(&csr_buf)?;
    let digest = hasher.finalize();
    writer
        .write_all(&digest)
        .map_err(|e| SnapshotError(format!("checksum write: {e}")))?;
    writer
        .flush()
        .map_err(|e| SnapshotError(format!("flush: {e}")))?;
    drop(writer);
    fs::rename(&tmp, path).map_err(|e| SnapshotError(format!("rename {}: {e}", path.display())))?;
    Ok(csr_offset
        .saturating_add(csr_len)
        .saturating_add(digest.len() as u64))
}

pub fn read_v2_file(path: &Path) -> Result<SnapshotV2Data, SnapshotError> {
    let file =
        File::open(path).map_err(|e| SnapshotError(format!("open {}: {e}", path.display())))?;
    let mut raw = Vec::new();
    BufReader::new(file)
        .read_to_end(&mut raw)
        .map_err(|e| SnapshotError(format!("read {}: {e}", path.display())))?;
    if raw.len() < PAGE_ALIGN_BYTES + 32 || &raw[0..8] != SNAPSHOT_V2_MAGIC {
        return Err(SnapshotError("bad v2 magic or truncated header".into()));
    }
    let (body, checksum) = raw.split_at(raw.len() - 32);
    if Sha256::digest(body).as_slice() != checksum {
        return Err(SnapshotError("v2 checksum mismatch".into()));
    }
    let version = u32::from_le_bytes([body[8], body[9], body[10], body[11]]);
    if version != SNAPSHOT_V2_VERSION {
        return Err(SnapshotError(format!("unsupported v2 version {version}")));
    }
    let dim = u32::from_le_bytes([body[12], body[13], body[14], body[15]]);
    let node_count = u32::from_le_bytes([body[16], body[17], body[18], body[19]]);
    let layer_count = u32::from_le_bytes([body[20], body[21], body[22], body[23]]);
    let precision = parse_precision_tag(body[24])?;
    let vectors_offset = u64::from_le_bytes([
        body[32], body[33], body[34], body[35], body[36], body[37], body[38], body[39],
    ]);
    let vectors_len = u64::from_le_bytes([
        body[40], body[41], body[42], body[43], body[44], body[45], body[46], body[47],
    ]);
    let csr_offset = u64::from_le_bytes([
        body[48], body[49], body[50], body[51], body[52], body[53], body[54], body[55],
    ]);
    let csr_len = u64::from_le_bytes([
        body[56], body[57], body[58], body[59], body[60], body[61], body[62], body[63],
    ]);

    if !vectors_offset.is_multiple_of(PAGE_ALIGN_BYTES as u64)
        || !csr_offset.is_multiple_of(PAGE_ALIGN_BYTES as u64)
    {
        return Err(SnapshotError("v2 sections are not page-aligned".into()));
    }
    let vec_end = vectors_offset
        .checked_add(vectors_len)
        .filter(|&e| e <= body.len() as u64)
        .ok_or_else(|| SnapshotError("v2 vector section out of bounds".into()))?;
    let csr_end = csr_offset
        .checked_add(csr_len)
        .filter(|&e| e <= body.len() as u64)
        .ok_or_else(|| SnapshotError("v2 csr section out of bounds".into()))?;

    let vec_slice = &body[vectors_offset as usize..vec_end as usize];
    let dim_u = dim as usize;
    let count_u = node_count as usize;
    let mut rows: Vec<Vec<f32>> = Vec::with_capacity(count_u);
    match precision {
        VectorPrecision::F32 => {
            if vec_slice.len() != count_u.saturating_mul(dim_u).saturating_mul(4) {
                return Err(SnapshotError(
                    "v2 f32 vector section length mismatch".into(),
                ));
            }
            for row_bytes in vec_slice.chunks_exact(dim_u * 4) {
                let row: Vec<f32> = row_bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect();
                rows.push(row);
            }
        }
        VectorPrecision::F16 => {
            if vec_slice.len() != count_u.saturating_mul(dim_u).saturating_mul(2) {
                return Err(SnapshotError(
                    "v2 f16 vector section length mismatch".into(),
                ));
            }
            for row_bytes in vec_slice.chunks_exact(dim_u * 2) {
                let row: Vec<f32> = row_bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| super::arena::f16_bits_to_f32(u16::from_le_bytes(*c)))
                    .collect();
                rows.push(row);
            }
        }
        VectorPrecision::I8 => {
            let scale_bytes = count_u.saturating_mul(4);
            let data_bytes = count_u.saturating_mul(dim_u);
            if vec_slice.len() != scale_bytes.saturating_add(data_bytes) {
                return Err(SnapshotError("v2 i8 vector section length mismatch".into()));
            }
            let scales: Vec<f32> = vec_slice[..scale_bytes]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c))
                .collect();
            for (row_bytes, &scale) in vec_slice[scale_bytes..]
                .chunks_exact(dim_u)
                .zip(scales.iter())
            {
                let row: Vec<f32> = row_bytes
                    .iter()
                    .map(|&b| f32::from(b as i8) * scale)
                    .collect();
                rows.push(row);
            }
        }
    }
    let arena = VectorArena::from_f32_rows(dim_u, &rows, precision);

    let csr_slice = &body[csr_offset as usize..csr_end as usize];
    let mut at = 0usize;
    let mut layers = Vec::with_capacity(layer_count as usize);
    for _ in 0..layer_count {
        if at + 8 > csr_slice.len() {
            return Err(SnapshotError("truncated v2 csr layer header".into()));
        }
        let off_len = u32::from_le_bytes([
            csr_slice[at],
            csr_slice[at + 1],
            csr_slice[at + 2],
            csr_slice[at + 3],
        ]) as usize;
        let nbr_len = u32::from_le_bytes([
            csr_slice[at + 4],
            csr_slice[at + 5],
            csr_slice[at + 6],
            csr_slice[at + 7],
        ]) as usize;
        at += 8;
        let need = off_len.saturating_add(nbr_len).saturating_mul(4);
        if at + need > csr_slice.len() {
            return Err(SnapshotError("truncated v2 csr layer payload".into()));
        }
        let offsets: Vec<u32> = csr_slice[at..at + off_len * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        at += off_len * 4;
        let neighbors: Vec<u32> = csr_slice[at..at + nbr_len * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        at += nbr_len * 4;
        let mut nested = Vec::with_capacity(offsets.len().saturating_sub(1));
        for pair in offsets.windows(2) {
            let s = pair[0] as usize;
            let e = (pair[1] as usize).min(neighbors.len());
            if s <= e {
                nested.push(neighbors[s..e].iter().map(|&n| n as usize).collect());
            } else {
                nested.push(Vec::new());
            }
        }
        layers.push(LayerAdjacency::from_nested(&nested));
    }

    Ok(SnapshotV2Data {
        header: SnapshotV2Header {
            dim,
            node_count,
            layer_count,
            precision,
            vectors_offset,
            vectors_len,
            csr_offset,
            csr_len,
        },
        arena,
        layers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_aligned_v2_snapshot_round_trips_f16_and_i8_and_rejects_corruption() {
        let dir = tempfile::tempdir().expect("tempdir");
        let rows = vec![
            vec![0.5, -0.25, 0.75, 0.125],
            vec![-0.5, 0.5, 0.25, -0.75],
            vec![0.1, 0.2, 0.3, 0.4],
        ];
        let layer0 = LayerAdjacency::from_nested(&[vec![1, 2], vec![0, 2], vec![0, 1]]);
        for precision in [
            VectorPrecision::F32,
            VectorPrecision::F16,
            VectorPrecision::I8,
        ] {
            let path = dir.path().join(format!("snap_{precision:?}.hnsw2"));
            let written = write_v2_file(&path, 4, &rows, precision, std::slice::from_ref(&layer0))
                .expect("write");
            assert!(written > PAGE_ALIGN_BYTES as u64);
            let loaded = read_v2_file(&path).expect("read");
            assert_eq!(loaded.header.vectors_offset, PAGE_ALIGN_BYTES as u64);
            assert_eq!(loaded.header.csr_offset % PAGE_ALIGN_BYTES as u64, 0);
            assert_eq!(loaded.arena.len(), 3);
            assert_eq!(loaded.layers.len(), 1);
            assert_eq!(loaded.layers[0].neighbors_of(0), &[1, 2]);
        }

        let bad_path = dir.path().join("corrupt.hnsw2");
        write_v2_file(&bad_path, 4, &rows, VectorPrecision::F16, &[layer0]).expect("write");
        let mut bytes = fs::read(&bad_path).expect("read");
        bytes[PAGE_ALIGN_BYTES + 2] ^= 0xFF;
        fs::write(&bad_path, bytes).expect("corrupt");
        assert!(read_v2_file(&bad_path).is_err());
    }
}
