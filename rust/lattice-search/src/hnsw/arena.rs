use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorPrecision {
    F32,
    F16,
    I8,
}

#[derive(Debug, Clone)]
pub enum VectorStorage {
    F32(Box<[f32]>),
    F16(Box<[u16]>),
    I8(Box<[i8]>),
}

#[derive(Debug, Clone)]
pub struct VectorArena {
    dim: usize,
    count: usize,
    storage: VectorStorage,
    scales: Box<[f32]>,
}

impl VectorArena {
    pub(super) fn row(&self, i: usize) -> Vec<f32> {
        let range = i * self.dim..(i + 1) * self.dim;
        match &self.storage {
            VectorStorage::F32(v) => v[range].to_vec(),
            VectorStorage::F16(v) => v[range].iter().copied().map(f16_bits_to_f32).collect(),
            VectorStorage::I8(v) => v[range]
                .iter()
                .map(|&x| f32::from(x) * self.scales[i])
                .collect(),
        }
    }

    pub fn from_f32_rows(dim: usize, rows: &[Vec<f32>], precision: VectorPrecision) -> Self {
        let count = rows.len();
        let total = count.saturating_mul(dim);
        match precision {
            VectorPrecision::F32 => {
                let mut data = Vec::with_capacity(total);
                for row in rows {
                    for i in 0..dim {
                        data.push(row.get(i).copied().unwrap_or(0.0));
                    }
                }
                Self {
                    dim,
                    count,
                    storage: VectorStorage::F32(data.into_boxed_slice()),
                    scales: Vec::new().into_boxed_slice(),
                }
            }
            VectorPrecision::F16 => {
                let mut data = Vec::with_capacity(total);
                for row in rows {
                    for i in 0..dim {
                        data.push(f32_to_f16_bits(row.get(i).copied().unwrap_or(0.0)));
                    }
                }
                Self {
                    dim,
                    count,
                    storage: VectorStorage::F16(data.into_boxed_slice()),
                    scales: Vec::new().into_boxed_slice(),
                }
            }
            VectorPrecision::I8 => {
                let mut data = Vec::with_capacity(total);
                let mut scales = Vec::with_capacity(count);
                for row in rows {
                    let max_abs = row
                        .iter()
                        .take(dim)
                        .fold(0.0f32, |acc, &v| acc.max(v.abs()));
                    let scale = if max_abs > 0.0 { max_abs / 127.0 } else { 1.0 };
                    let inv = 1.0 / scale;
                    scales.push(scale);
                    for i in 0..dim {
                        let v = row.get(i).copied().unwrap_or(0.0);
                        let q = (v * inv).round().clamp(-127.0, 127.0) as i8;
                        data.push(q);
                    }
                }
                Self {
                    dim,
                    count,
                    storage: VectorStorage::I8(data.into_boxed_slice()),
                    scales: scales.into_boxed_slice(),
                }
            }
        }
    }

    pub fn dim(&self) -> usize {
        self.dim
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn precision(&self) -> VectorPrecision {
        match self.storage {
            VectorStorage::F32(_) => VectorPrecision::F32,
            VectorStorage::F16(_) => VectorPrecision::F16,
            VectorStorage::I8(_) => VectorPrecision::I8,
        }
    }

    pub fn heap_bytes(&self) -> usize {
        let data_bytes = match &self.storage {
            VectorStorage::F32(slice) => slice.len() * std::mem::size_of::<f32>(),
            VectorStorage::F16(slice) => slice.len() * std::mem::size_of::<u16>(),
            VectorStorage::I8(slice) => slice.len() * std::mem::size_of::<i8>(),
        };
        data_bytes + self.scales.len() * std::mem::size_of::<f32>()
    }

    pub fn dot_query(&self, id: usize, query: &[f32]) -> f32 {
        if id >= self.count || query.len() < self.dim || self.dim == 0 {
            return 0.0;
        }
        let start = id * self.dim;
        let end = start + self.dim;
        let q = &query[..self.dim];
        match &self.storage {
            VectorStorage::F32(data) => dot_f32(&data[start..end], q),
            VectorStorage::F16(data) => dot_f16(&data[start..end], q),
            VectorStorage::I8(data) => {
                let scale = self.scales.get(id).copied().unwrap_or(1.0);
                dot_i8(&data[start..end], q) * scale
            }
        }
    }

    pub fn search_top_k(
        &self,
        query: &[f32],
        k: usize,
        rescore_f32: Option<&[Vec<f32>]>,
    ) -> Vec<(usize, f32)> {
        if k == 0 || self.count == 0 {
            return Vec::new();
        }
        let oversample = if rescore_f32.is_some() && self.precision() != VectorPrecision::F32 {
            k.saturating_mul(4).min(self.count)
        } else {
            k.min(self.count)
        };
        let mut scores: Vec<(usize, f32)> = (0..self.count)
            .map(|id| (id, self.dot_query(id, query)))
            .collect();
        scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        scores.truncate(oversample);
        if let Some(exact) = rescore_f32 {
            for (id, score) in &mut scores {
                if let Some(row) = exact.get(*id) {
                    *score = dot_f32(row, &query[..self.dim.min(row.len())]);
                }
            }
            scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        }
        scores.truncate(k);
        scores
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerAdjacency {
    offsets: Box<[u32]>,
    neighbors: Box<[u32]>,
}

impl LayerAdjacency {
    pub fn from_nested(lists: &[Vec<usize>]) -> Self {
        let mut offsets = Vec::with_capacity(lists.len() + 1);
        let total_edges: usize = lists.iter().map(Vec::len).sum();
        let mut neighbors = Vec::with_capacity(total_edges);
        offsets.push(0);
        for list in lists {
            for &neighbor in list {
                neighbors.push(u32::try_from(neighbor).unwrap_or(u32::MAX));
            }
            offsets.push(u32::try_from(neighbors.len()).unwrap_or(u32::MAX));
        }
        Self {
            offsets: offsets.into_boxed_slice(),
            neighbors: neighbors.into_boxed_slice(),
        }
    }

    pub fn node_count(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    pub fn edge_count(&self) -> usize {
        self.neighbors.len()
    }

    pub fn neighbors_of(&self, node: usize) -> &[u32] {
        let Some(&start) = self.offsets.get(node) else {
            return &[];
        };
        let Some(&end) = self.offsets.get(node + 1) else {
            return &[];
        };
        let start = start as usize;
        let end = (end as usize).min(self.neighbors.len());
        if start <= end {
            &self.neighbors[start..end]
        } else {
            &[]
        }
    }

    pub fn offsets(&self) -> &[u32] {
        &self.offsets
    }

    pub fn flat_neighbors(&self) -> &[u32] {
        &self.neighbors
    }

    pub fn heap_bytes(&self) -> usize {
        (self.offsets.len() + self.neighbors.len()) * std::mem::size_of::<u32>()
    }
}

fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    let mut s0 = 0.0f32;
    let mut s1 = 0.0f32;
    let mut s2 = 0.0f32;
    let mut s3 = 0.0f32;
    let chunks = a.len().min(b.len()) / 4;
    for i in 0..chunks {
        let k = i * 4;
        s0 += a[k] * b[k];
        s1 += a[k + 1] * b[k + 1];
        s2 += a[k + 2] * b[k + 2];
        s3 += a[k + 3] * b[k + 3];
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    for i in (chunks * 4)..a.len().min(b.len()) {
        sum += a[i] * b[i];
    }
    sum
}

fn dot_f16(a: &[u16], b: &[f32]) -> f32 {
    let mut sum = 0.0f32;
    for (&bits, &qv) in a.iter().zip(b.iter()) {
        sum += f16_bits_to_f32(bits) * qv;
    }
    sum
}

fn dot_i8(a: &[i8], b: &[f32]) -> f32 {
    let mut s0 = 0.0f32;
    let mut s1 = 0.0f32;
    let mut s2 = 0.0f32;
    let mut s3 = 0.0f32;
    let chunks = a.len().min(b.len()) / 4;
    for i in 0..chunks {
        let k = i * 4;
        s0 += f32::from(a[k]) * b[k];
        s1 += f32::from(a[k + 1]) * b[k + 1];
        s2 += f32::from(a[k + 2]) * b[k + 2];
        s3 += f32::from(a[k + 3]) * b[k + 3];
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    for i in (chunks * 4)..a.len().min(b.len()) {
        sum += f32::from(a[i]) * b[i];
    }
    sum
}

pub fn f32_to_f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;
    if exp == 255 {
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let new_exp = exp - 127 + 15;
    if new_exp >= 31 {
        return sign | 0x7c00;
    }
    if new_exp <= 0 {
        if new_exp < -10 {
            return sign;
        }
        let shifted = (mant | 0x0080_0000) >> (14 - new_exp);
        return sign | ((shifted + 1) >> 1) as u16;
    }
    let rounded = (mant + 0x0000_1000) >> 13;
    if rounded == 0x0400 {
        sign | (((new_exp + 1) as u16) << 10)
    } else {
        sign | ((new_exp as u16) << 10) | (rounded as u16 & 0x03ff)
    }
}

pub fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = u32::from((bits >> 10) & 0x1f);
    let mant = u32::from(bits & 0x03ff);
    let f32_bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127i32 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | ((e as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(f32_bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit_vec(seed: u64, dim: usize) -> Vec<f32> {
        let mut s = seed ^ 0x9e37_79b9_7f4a_7c15;
        let mut v: Vec<f32> = (0..dim)
            .map(|_| {
                s = s
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                ((s >> 40) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0
            })
            .collect();
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-6);
        for x in &mut v {
            *x /= norm;
        }
        v
    }

    #[test]
    fn f16_and_i8_arenas_shrink_memory_and_preserve_recall_at_10() {
        let dim = 64;
        let rows: Vec<Vec<f32>> = (0..400).map(|i| unit_vec(i as u64 + 1, dim)).collect();
        let arena_f32 = VectorArena::from_f32_rows(dim, &rows, VectorPrecision::F32);
        let arena_f16 = VectorArena::from_f32_rows(dim, &rows, VectorPrecision::F16);
        let arena_i8 = VectorArena::from_f32_rows(dim, &rows, VectorPrecision::I8);
        assert_eq!(arena_f16.heap_bytes() * 2, arena_f32.heap_bytes());
        assert!(arena_i8.heap_bytes() < arena_f32.heap_bytes() / 3);

        let mut f16_hits = 0usize;
        let mut i8_rescore_hits = 0usize;
        for q_idx in 0..20 {
            let query = unit_vec(10_000 + q_idx, dim);
            let exact: Vec<usize> = arena_f32
                .search_top_k(&query, 10, None)
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            let got_f16: Vec<usize> = arena_f16
                .search_top_k(&query, 10, None)
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            let got_i8: Vec<usize> = arena_i8
                .search_top_k(&query, 10, Some(&rows))
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            f16_hits += got_f16.iter().filter(|id| exact.contains(id)).count();
            i8_rescore_hits += got_i8.iter().filter(|id| exact.contains(id)).count();
        }
        assert!(f16_hits >= 198, "f16 recall@10 = {f16_hits}/200");
        assert!(
            i8_rescore_hits >= 198,
            "i8+rescore recall@10 = {i8_rescore_hits}/200"
        );
    }

    #[test]
    fn csr_layer_adjacency_round_trips_neighbors_compactly() {
        let nested = vec![vec![1, 2, 3], vec![], vec![0, 3], vec![2]];
        let csr = LayerAdjacency::from_nested(&nested);
        assert_eq!(csr.node_count(), 4);
        assert_eq!(csr.edge_count(), 6);
        assert_eq!(csr.neighbors_of(0), &[1, 2, 3]);
        assert_eq!(csr.neighbors_of(1), &[] as &[u32]);
        assert_eq!(csr.neighbors_of(2), &[0, 3]);
        assert_eq!(csr.neighbors_of(3), &[2]);
        assert_eq!(csr.heap_bytes(), (5 + 6) * 4);
    }
}
