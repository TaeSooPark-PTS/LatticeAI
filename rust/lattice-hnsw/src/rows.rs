pub(super) const BLOCK_ROWS: usize = 1024;
const FIRST_BLOCK_ROWS: usize = 16;

pub(super) struct BlockRows<T> {
    stride: usize,
    rows: usize,
    blocks: Vec<Vec<T>>,
}

impl<T: Copy + Default> BlockRows<T> {
    pub(super) fn new(stride: usize) -> Self {
        Self {
            stride,
            rows: 0,
            blocks: Vec::new(),
        }
    }

    fn tail_block(&mut self) -> &mut Vec<T> {
        let block_len = BLOCK_ROWS * self.stride;
        if self
            .blocks
            .last()
            .is_none_or(|block| block.len() >= block_len)
        {
            self.blocks.push(Vec::with_capacity(
                FIRST_BLOCK_ROWS.min(BLOCK_ROWS) * self.stride,
            ));
        }
        let stride = self.stride;
        let last = self.blocks.len() - 1;
        let block = &mut self.blocks[last];
        if block.len() + stride > block.capacity() {
            let target = (block.capacity() * 2).clamp(block.len() + stride, block_len);
            block.reserve_exact(target - block.len());
        }
        block
    }

    pub(super) fn push_row(&mut self, values: &[T]) {
        if self.stride == 0 {
            self.rows += 1;
            return;
        }
        let stride = self.stride;
        let block = self.tail_block();
        let start = block.len();
        block.extend(values.iter().copied().take(stride));
        block.resize(start + stride, T::default());
        self.rows += 1;
    }

    pub(super) fn push_default_row(&mut self) {
        self.push_row(&[]);
    }

    fn locate(&self, index: usize) -> Option<(usize, usize)> {
        if index >= self.rows {
            return None;
        }
        Some((index / BLOCK_ROWS, (index % BLOCK_ROWS) * self.stride))
    }

    pub(super) fn get(&self, index: usize) -> Option<&[T]> {
        if self.stride == 0 {
            return (index < self.rows).then_some(&[]);
        }
        let (block, start) = self.locate(index)?;
        self.blocks.get(block)?.get(start..start + self.stride)
    }

    pub(super) fn get_mut(&mut self, index: usize) -> Option<&mut [T]> {
        if self.stride == 0 {
            return (index < self.rows).then_some(&mut []);
        }
        let (block, start) = self.locate(index)?;
        let stride = self.stride;
        self.blocks.get_mut(block)?.get_mut(start..start + stride)
    }

    pub(super) fn row(&self, index: usize) -> &[T] {
        self.get(index).unwrap_or(&[])
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.blocks.capacity() * std::mem::size_of::<Vec<T>>()
            + self
                .blocks
                .iter()
                .map(|block| block.capacity() * std::mem::size_of::<T>())
                .sum::<usize>()
    }
}

pub(super) enum VectorStore {
    F32(BlockRows<f32>),
    F16(BlockRows<u16>),
    I8 {
        rows: BlockRows<i8>,
        scales: Vec<f32>,
    },
}

impl VectorStore {
    pub(super) fn new(dim: usize, precision: super::arena::VectorPrecision) -> Self {
        match precision {
            super::arena::VectorPrecision::F32 => Self::F32(BlockRows::new(dim)),
            super::arena::VectorPrecision::F16 => Self::F16(BlockRows::new(dim)),
            super::arena::VectorPrecision::I8 => Self::I8 {
                rows: BlockRows::new(dim),
                scales: Vec::new(),
            },
        }
    }

    pub(super) fn precision(&self) -> super::arena::VectorPrecision {
        match self {
            Self::F32(_) => super::arena::VectorPrecision::F32,
            Self::F16(_) => super::arena::VectorPrecision::F16,
            Self::I8 { .. } => super::arena::VectorPrecision::I8,
        }
    }

    pub(super) fn push_row(&mut self, values: &[f32]) {
        match self {
            Self::F32(rows) => rows.push_row(values),
            Self::F16(rows) => {
                let encoded: Vec<u16> = values
                    .iter()
                    .map(|&v| super::arena::f32_to_f16_bits(v))
                    .collect();
                rows.push_row(&encoded);
            }
            Self::I8 { rows, scales } => {
                let max_abs = values.iter().fold(0.0f32, |acc, &v| acc.max(v.abs()));
                let scale = if max_abs > 0.0 { max_abs / 127.0 } else { 1.0 };
                let inv = 1.0 / scale;
                let encoded: Vec<i8> = values
                    .iter()
                    .map(|&v| (v * inv).round().clamp(-127.0, 127.0) as i8)
                    .collect();
                rows.push_row(&encoded);
                scales.push(scale);
            }
        }
    }

    pub(super) fn dot_query(&self, slot: usize, query: &[f32]) -> f32 {
        match self {
            Self::F32(rows) => super::simd::dot(query, rows.row(slot)),
            Self::F16(rows) => {
                let row = rows.row(slot);
                row.iter()
                    .zip(query.iter())
                    .map(|(&bits, &q)| super::arena::f16_bits_to_f32(bits) * q)
                    .sum()
            }
            Self::I8 { rows, scales } => {
                let row = rows.row(slot);
                let scale = scales.get(slot).copied().unwrap_or(1.0);
                let acc: f32 = row
                    .iter()
                    .zip(query.iter())
                    .map(|(&q_val, &q)| f32::from(q_val) * q)
                    .sum();
                acc * scale
            }
        }
    }

    pub(super) fn row_cow(&self, slot: usize) -> std::borrow::Cow<'_, [f32]> {
        match self {
            Self::F32(rows) => std::borrow::Cow::Borrowed(rows.row(slot)),
            Self::F16(rows) => std::borrow::Cow::Owned(
                rows.row(slot)
                    .iter()
                    .map(|&bits| super::arena::f16_bits_to_f32(bits))
                    .collect(),
            ),
            Self::I8 { rows, scales } => {
                let scale = scales.get(slot).copied().unwrap_or(1.0);
                std::borrow::Cow::Owned(
                    rows.row(slot)
                        .iter()
                        .map(|&v| f32::from(v) * scale)
                        .collect(),
                )
            }
        }
    }

    pub(super) fn heap_bytes(&self) -> usize {
        match self {
            Self::F32(rows) => rows.heap_bytes(),
            Self::F16(rows) => rows.heap_bytes(),
            Self::I8 { rows, scales } => {
                rows.heap_bytes() + scales.capacity() * std::mem::size_of::<f32>()
            }
        }
    }
}

pub fn precision_from_env() -> super::arena::VectorPrecision {
    match std::env::var("LATTICEAI_HNSW_PRECISION")
        .ok()
        .as_deref()
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("f16") => super::arena::VectorPrecision::F16,
        Some("i8") => super::arena::VectorPrecision::I8,
        _ => super::arena::VectorPrecision::F32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_span_blocks_and_keep_their_values() {
        let mut rows = BlockRows::<u32>::new(3);
        for i in 0..(BLOCK_ROWS as u32 * 2 + 5) {
            rows.push_row(&[i, i + 1, i + 2]);
        }
        assert_eq!(rows.row(0), &[0, 1, 2]);
        assert_eq!(rows.row(BLOCK_ROWS), &[1024, 1025, 1026]);
        assert_eq!(rows.row(BLOCK_ROWS * 2 + 4), &[2052, 2053, 2054]);
        assert!(rows.get(BLOCK_ROWS * 2 + 5).is_none());
        assert!(rows.row(usize::MAX).is_empty());
        if let Some(row) = rows.get_mut(7) {
            row[1] = 99;
        }
        assert_eq!(rows.row(7), &[7, 99, 9]);
        assert!(rows.get_mut(usize::MAX).is_none());
    }

    #[test]
    fn unused_capacity_stays_below_one_block() {
        let stride = 384;
        let mut rows = BlockRows::<f32>::new(stride);
        let row = vec![0.5f32; stride];
        for _ in 0..20_000 {
            rows.push_row(&row);
        }
        let used = 20_000 * stride * 4;
        let slack = rows.heap_bytes() - used;
        assert!(slack <= BLOCK_ROWS * stride * 4, "slack {slack}");
    }

    #[test]
    fn short_rows_are_padded_and_zero_stride_only_counts() {
        let mut rows = BlockRows::<u32>::new(4);
        rows.push_row(&[9]);
        rows.push_default_row();
        assert_eq!(rows.row(0), &[9, 0, 0, 0]);
        assert_eq!(rows.row(1), &[0, 0, 0, 0]);
        let mut empty = BlockRows::<f32>::new(0);
        empty.push_row(&[]);
        assert_eq!(empty.get(0), Some(&[][..]));
        assert!(empty.get(1).is_none());
        assert!(empty.get_mut(0).is_some());
        assert_eq!(empty.heap_bytes(), 0);
    }
}
