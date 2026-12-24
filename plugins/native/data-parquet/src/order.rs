//! Sorts rows, and keeps only as many as are asked for.

use arrow::array::{RecordBatch, UInt32Array};
use arrow::compute::{concat_batches, take_record_batch, SortOptions};
use arrow::datatypes::SchemaRef;
use arrow::row::{RowConverter, SortField};
use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde::Deserialize;

use crate::schema::position;

/// Most memory for rows that wait to be sorted.
const MOST_BYTES: usize = 384 * 1024 * 1024;

/// One column to sort by. Missing values come last.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct By {
    pub column: String,
    #[serde(default)]
    pub descending: bool,
}

/// Collects rows and gives them back in order.
pub struct Sorter {
    schema: SchemaRef,
    by: Vec<(usize, SortOptions)>,
    /// Rows beyond this place never matter.
    most: usize,
    batches: Vec<RecordBatch>,
    rows: usize,
    bytes: usize,
}

fn broken(error: impl std::fmt::Display) -> PackError {
    PackError::invalid(format!("cannot sort: {error}")).at("/order_by")
}

impl Sorter {
    pub fn new(schema: SchemaRef, by: &[By], most: Option<usize>) -> PackResult<Self> {
        let by = by
            .iter()
            .enumerate()
            .map(|(index, by)| {
                let column = position(&schema, &by.column)
                    .map_err(|error| error.at(format!("/order_by/{index}/column")))?;
                let options = SortOptions::new(by.descending, false);
                Ok((column, options))
            })
            .collect::<PackResult<Vec<_>>>()?;
        Ok(Self {
            schema,
            by,
            most: most.unwrap_or(usize::MAX),
            batches: Vec::new(),
            rows: 0,
            bytes: 0,
        })
    }

    pub fn push(&mut self, batch: RecordBatch) -> PackResult<()> {
        const SOME: usize = 64 * 1024;
        self.rows += batch.num_rows();
        self.bytes += batch.get_array_memory_size();
        self.batches.push(batch);
        if self.rows > self.most.saturating_mul(4).max(SOME) || self.bytes > MOST_BYTES {
            self.shrink()?;
        }
        if self.bytes > MOST_BYTES {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "too many rows to sort; use a filter, fewer columns or a limit",
            )
            .at("/order_by"));
        }
        Ok(())
    }

    fn shrink(&mut self) -> PackResult<()> {
        if self.rows > self.most {
            let sorted = self.sorted()?;
            self.rows = sorted.num_rows();
            self.bytes = sorted.get_array_memory_size();
            self.batches = vec![sorted];
        }
        Ok(())
    }

    fn sorted(&mut self) -> PackResult<RecordBatch> {
        let all =
            concat_batches(&self.schema, &std::mem::take(&mut self.batches)).map_err(broken)?;
        let fields = self
            .by
            .iter()
            .map(|(column, options)| {
                let data_type = self.schema.field(*column).data_type().clone();
                SortField::new_with_options(data_type, *options)
            })
            .collect();
        let columns: Vec<_> = self
            .by
            .iter()
            .map(|(column, _)| all.column(*column).clone())
            .collect();
        let keys = RowConverter::new(fields)
            .and_then(|converter| converter.convert_columns(&columns))
            .map_err(broken)?;
        let count = u32::try_from(all.num_rows())
            .map_err(|_| PackError::new(ErrorCode::LimitExceeded, "too many rows to sort"))?;
        let mut order: Vec<u32> = (0..count).collect();
        // WHY: the row number makes equal keys keep the order of the file.
        let compare = |a: &u32, b: &u32| {
            keys.row(*a as usize)
                .cmp(&keys.row(*b as usize))
                .then_with(|| a.cmp(b))
        };
        if self.most < order.len() {
            order.select_nth_unstable_by(self.most, compare);
            order.truncate(self.most);
        }
        order.sort_unstable_by(compare);
        take_record_batch(&all, &UInt32Array::from(order)).map_err(broken)
    }

    pub fn finish(mut self) -> PackResult<RecordBatch> {
        self.sorted()
    }

    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }
}
