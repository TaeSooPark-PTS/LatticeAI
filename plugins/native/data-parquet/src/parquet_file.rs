//! Reads as little of a Parquet file as a question needs, and writes Parquet files.
//!
//! The footer says where every column of every row group lies and how large its values are. A
//! [`Scan`] leaves out row groups that cannot meet the condition, then pages, then fetches the
//! columns of the condition, and the other columns only for rows that met it.

use std::ops::Range;
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, RecordBatch};
use arrow::compute::{sort_to_indices, take, SortOptions};
use arrow::datatypes::SchemaRef;
use arrow::error::ArrowError;
use bytes::Bytes;
use lattice_pack_sdk::{PackError, PackResult};
use parquet::arrow::arrow_reader::statistics::StatisticsConverter;
use parquet::arrow::arrow_reader::{
    ArrowPredicateFn, ArrowReaderMetadata, ArrowReaderOptions, RowFilter, RowGroupSelection,
    RowSelection,
};
use parquet::arrow::push_decoder::{ParquetPushDecoder, ParquetPushDecoderBuilder};
use parquet::arrow::{ArrowWriter, ProjectionMask};
use parquet::basic::{GzipLevel, ZstdLevel};
use parquet::errors::ParquetError;
use parquet::file::metadata::{PageIndexPolicy, ParquetMetaData, ParquetMetaDataPushDecoder};
use parquet::file::properties::WriterProperties;
use parquet::DecodeResult;
use serde::Serialize;
use serde_json::Value;

use crate::error::fail;
use crate::filter::{Bounds, Filter, Reach, Test};
use crate::sink::Sink;
use crate::source::Source;
use crate::value::cell;
use crate::write::{Compression, WriteOptions};

/// Rows of one batch.
const BATCH: usize = 8_192;
/// How much of the end is read at first. It holds the whole footer of most files.
const TAIL: u64 = 64 * 1024;

pub fn is_parquet(head: &[u8]) -> bool {
    head.starts_with(b"PAR1") || head.starts_with(b"PARE")
}

/// A Parquet file with its footer read.
pub struct ParquetFile<'a> {
    source: &'a Source<'a>,
    metadata: ArrowReaderMetadata,
}

/// How much of a file a scan could leave alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub row_groups: usize,
    pub row_groups_read: usize,
    pub pages: usize,
    pub pages_read: usize,
}

impl<'a> ParquetFile<'a> {
    pub fn open(source: &'a Source<'a>) -> PackResult<Self> {
        let broken = |error: ParquetError| fail(source.name(), &error);
        let size = source.size();
        let mut decoder = ParquetMetaDataPushDecoder::try_new(size)
            .map_err(broken)?
            .with_page_index_policy(PageIndexPolicy::Optional);
        let tail = size.saturating_sub(TAIL)..size;
        decoder
            .push_range(
                tail.clone(),
                source.range(tail.start, tail.end - tail.start)?,
            )
            .map_err(broken)?;
        let metadata = loop {
            match decoder.try_decode().map_err(broken)? {
                DecodeResult::Data(metadata) => break metadata,
                DecodeResult::NeedsData(ranges) => {
                    let parts = fetch(source, &ranges)?;
                    decoder.push_ranges(ranges, parts).map_err(broken)?;
                }
                DecodeResult::Finished => {
                    return Err(PackError::internal("the footer ended too early"));
                }
            }
        };
        let options = ArrowReaderOptions::new().with_page_index_policy(PageIndexPolicy::Optional);
        Ok(Self {
            source,
            metadata: ArrowReaderMetadata::try_new(Arc::new(metadata), options).map_err(broken)?,
        })
    }

    pub fn schema(&self) -> &SchemaRef {
        self.metadata.schema()
    }

    pub fn metadata(&self) -> &Arc<ParquetMetaData> {
        self.metadata.metadata()
    }

    /// What the footer says about one column in every row group.
    pub fn bounds(&self, column: &str) -> Option<Bounds> {
        let groups = self.metadata().row_groups();
        let converter = self.statistics(column)?;
        Some(Bounds {
            smallest: converter.row_group_mins(groups).ok()?,
            largest: converter.row_group_maxes(groups).ok()?,
            nulls: converter.row_group_null_counts(groups).ok()?,
            rows: groups
                .iter()
                .map(|group| u64::try_from(group.num_rows()).ok())
                .collect(),
        })
    }

    fn statistics<'b>(&'b self, column: &'b str) -> Option<StatisticsConverter<'b>> {
        StatisticsConverter::try_new(column, self.schema(), self.metadata.parquet_schema())
            .ok()
            .map(|converter| converter.with_missing_null_counts_as_zero(false))
    }

    /// Reads these columns of the rows that meet the condition.
    pub fn scan(&self, columns: &[usize], filter: Option<&Filter>) -> PackResult<Scan<'a>> {
        let broken = |error: ParquetError| fail(self.source.name(), &error);
        let groups = self.metadata().num_row_groups();
        let mut skipped = Skipped {
            row_groups: groups,
            ..Skipped::default()
        };
        let mut chosen: Vec<usize> = (0..groups).collect();
        if let Some(filter) = filter {
            let reach = filter
                .reach(groups, &|test: &Test| self.bounds(&test.name))
                .map_err(|error| fail(self.source.name(), &error))?;
            chosen.retain(|group| reach.may_meet[*group]);
        }
        let mut selections = Vec::with_capacity(chosen.len());
        for group in chosen {
            let rows = match filter {
                Some(filter) => self.pages(filter, group, &mut skipped)?,
                None => None,
            };
            if rows.as_ref().is_none_or(RowSelection::selects_any) {
                skipped.row_groups_read += 1;
                selections.push(RowGroupSelection::new(group, rows));
            }
        }
        let schema = self.metadata.parquet_schema();
        let mut builder = ParquetPushDecoderBuilder::new_with_metadata(self.metadata.clone())
            .with_batch_size(BATCH)
            .with_projection(ProjectionMask::roots(schema, columns.iter().copied()))
            .with_row_group_selections(selections);
        if let Some(filter) = filter {
            builder = builder.with_row_filter(self.row_filter(filter));
        }
        let mut ordered: Vec<usize> = columns.to_vec();
        ordered.sort_unstable();
        ordered.dedup();
        let order = columns
            .iter()
            .filter_map(|column| ordered.binary_search(column).ok())
            .collect();
        let output = self
            .schema()
            .project(columns)
            .map_err(|e| fail(self.source.name(), &e))?;
        Ok(Scan {
            source: self.source,
            decoder: builder.build().map_err(broken)?,
            schema: Arc::new(output),
            order,
            skipped,
        })
    }

    /// Tests that are joined with `and` run one after the other, so that later columns are read
    /// only where the earlier ones hold.
    fn row_filter(&self, filter: &Filter) -> RowFilter {
        let steps: Vec<Filter> = match filter {
            Filter::And(filters) => filters.clone(),
            other => vec![other.clone()],
        };
        RowFilter::new(
            steps
                .into_iter()
                .map(|step| {
                    let mut needed: Vec<usize> =
                        step.tests().iter().map(|test| test.column).collect();
                    needed.sort_unstable();
                    needed.dedup();
                    let mask = ProjectionMask::roots(
                        self.metadata.parquet_schema(),
                        needed.iter().copied(),
                    );
                    let place = move |column: usize| needed.binary_search(&column).unwrap_or(0);
                    let test = move |batch: RecordBatch| step.select(&batch, &place);
                    Box::new(ArrowPredicateFn::new(mask, test)) as _
                })
                .collect(),
        )
    }

    /// Rows of a row group whose pages may meet the condition, if the file has a page index.
    fn pages(
        &self,
        filter: &Filter,
        group: usize,
        skipped: &mut Skipped,
    ) -> PackResult<Option<RowSelection>> {
        let rows = self.metadata().row_group(group).num_rows() as usize;
        let mut seen = Seen::default();
        let spans = self
            .spans(filter, group, rows, &mut seen)
            .map_err(|error| fail(self.source.name(), &error))?;
        skipped.pages += seen.pages;
        skipped.pages_read += seen.kept;
        Ok((seen.pages > 0)
            .then(|| RowSelection::from_consecutive_ranges(spans.may_meet.into_iter(), rows)))
    }

    fn spans(
        &self,
        filter: &Filter,
        group: usize,
        rows: usize,
        seen: &mut Seen,
    ) -> Result<Spans, ArrowError> {
        match filter {
            Filter::And(filters) => {
                let mut all = Spans::new(rows, true, false);
                for filter in filters {
                    let one = self.spans(filter, group, rows, seen)?;
                    all.may_meet = intersect(&all.may_meet, &one.may_meet);
                    all.may_fail = unite(&all.may_fail, &one.may_fail);
                }
                Ok(all)
            }
            Filter::Or(filters) => {
                let mut any = Spans::new(rows, false, true);
                for filter in filters {
                    let one = self.spans(filter, group, rows, seen)?;
                    any.may_meet = unite(&any.may_meet, &one.may_meet);
                    any.may_fail = intersect(&any.may_fail, &one.may_fail);
                }
                Ok(any)
            }
            Filter::Not(filter) => {
                let one = self.spans(filter, group, rows, seen)?;
                Ok(Spans {
                    may_meet: one.may_fail,
                    may_fail: one.may_meet,
                })
            }
            Filter::Test(test) => {
                let Some(bounds) = self.page_bounds(&test.name, group) else {
                    return Ok(Spans::new(rows, true, true));
                };
                let lengths: Vec<usize> =
                    bounds.rows.iter().flatten().map(|n| n as usize).collect();
                if lengths.len() != bounds.smallest.len() || lengths.iter().sum::<usize>() != rows {
                    return Ok(Spans::new(rows, true, true));
                }
                let reach = Filter::Test(test.clone()).reach(lengths.len(), &|_| {
                    Some(Bounds {
                        smallest: bounds.smallest.clone(),
                        largest: bounds.largest.clone(),
                        nulls: bounds.nulls.clone(),
                        rows: bounds.rows.clone(),
                    })
                })?;
                seen.pages += lengths.len();
                seen.kept += reach.may_meet.iter().filter(|meets| **meets).count();
                Ok(Spans::of(&reach, &lengths))
            }
        }
    }

    fn page_bounds(&self, column: &str, group: usize) -> Option<Bounds> {
        let metadata = self.metadata();
        let converter = self.statistics(column)?;
        let index = metadata.page_index()?.as_ref();
        let group = &group;
        Some(Bounds {
            smallest: converter.data_page_mins(index, [group]).ok()?,
            largest: converter.data_page_maxes(index, [group]).ok()?,
            nulls: converter.data_page_null_counts(index, [group]).ok()?,
            rows: converter
                .data_page_row_counts(index, metadata.row_groups(), [group])
                .ok()??,
        })
    }
}

#[derive(Default)]
struct Seen {
    pages: usize,
    kept: usize,
}

/// Rows that may meet a condition and rows that may fail it, as sorted ranges.
struct Spans {
    may_meet: Vec<Range<usize>>,
    may_fail: Vec<Range<usize>>,
}

impl Spans {
    fn new(rows: usize, may_meet: bool, may_fail: bool) -> Self {
        let all = |yes: bool| {
            if yes {
                std::iter::once(0..rows).collect()
            } else {
                Vec::new()
            }
        };
        Self {
            may_meet: all(may_meet),
            may_fail: all(may_fail),
        }
    }

    fn of(reach: &Reach, lengths: &[usize]) -> Self {
        let ranges = |chosen: &[bool]| {
            let mut ranges: Vec<Range<usize>> = Vec::new();
            let mut start = 0;
            for (chosen, length) in chosen.iter().zip(lengths) {
                let end = start + length;
                match ranges.last_mut() {
                    Some(last) if *chosen && last.end == start => last.end = end,
                    _ if *chosen && end > start => ranges.push(start..end),
                    _ => {}
                }
                start = end;
            }
            ranges
        };
        Self {
            may_meet: ranges(&reach.may_meet),
            may_fail: ranges(&reach.may_fail),
        }
    }
}

fn intersect(a: &[Range<usize>], b: &[Range<usize>]) -> Vec<Range<usize>> {
    let (mut i, mut j) = (0, 0);
    let mut common = Vec::new();
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        let shared = x.start.max(y.start)..x.end.min(y.end);
        if !shared.is_empty() {
            common.push(shared);
        }
        if x.end <= y.end {
            i += 1;
        } else {
            j += 1;
        }
    }
    common
}

fn unite(a: &[Range<usize>], b: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut all = [a, b].concat();
    all.sort_unstable_by_key(|range| range.start);
    let mut joined: Vec<Range<usize>> = Vec::with_capacity(all.len());
    for range in all {
        match joined.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    joined
}

fn fetch(source: &Source<'_>, ranges: &[Range<u64>]) -> PackResult<Vec<Bytes>> {
    ranges
        .iter()
        .map(|range| source.range(range.start, range.end.saturating_sub(range.start)))
        .collect()
}

/// The batches of a [`ParquetFile::scan`].
pub struct Scan<'a> {
    source: &'a Source<'a>,
    decoder: ParquetPushDecoder,
    schema: SchemaRef,
    /// Where the asked columns are among the decoded ones, which keep the order of the file.
    order: Vec<usize>,
    pub skipped: Skipped,
}

impl Scan<'_> {
    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn read(&mut self) -> PackResult<Option<RecordBatch>> {
        let name = self.source.name();
        loop {
            match self
                .decoder
                .try_decode()
                .map_err(|error| fail(name, &error))?
            {
                DecodeResult::NeedsData(ranges) => {
                    let parts = fetch(self.source, &ranges)?;
                    self.decoder
                        .push_ranges(ranges, parts)
                        .map_err(|error| fail(name, &error))?;
                }
                DecodeResult::Data(batch) => {
                    return batch
                        .project(&self.order)
                        .map(Some)
                        .map_err(|error| fail(name, &error));
                }
                DecodeResult::Finished => return Ok(None),
            }
        }
    }
}

/// A Parquet writer with the settings of the pack.
pub fn writer(
    sink: Sink,
    schema: SchemaRef,
    options: &WriteOptions,
) -> PackResult<ArrowWriter<Sink>> {
    const ROWS: usize = 256 * 1024;
    const BYTES: usize = 128 * 1024 * 1024;
    let compression = match options.compression.unwrap_or_default() {
        Compression::None => parquet::basic::Compression::UNCOMPRESSED,
        Compression::Snappy => parquet::basic::Compression::SNAPPY,
        Compression::Lz4 => parquet::basic::Compression::LZ4_RAW,
        Compression::Zstd => parquet::basic::Compression::ZSTD(ZstdLevel::default()),
        Compression::Gzip => parquet::basic::Compression::GZIP(GzipLevel::default()),
    };
    let rows = options
        .row_group_rows
        .map_or(ROWS, |rows| rows.max(1) as usize);
    let properties = WriterProperties::builder()
        .set_compression(compression)
        .set_created_by("lattice-data-parquet".into())
        .set_max_row_group_row_count(Some(rows))
        .set_max_row_group_bytes(Some(BYTES))
        .build();
    ArrowWriter::try_new(sink, schema, Some(properties))
        .map_err(|error| PackError::unsupported(format!("Parquet cannot hold this table: {error}")))
}

/// How many rows the footer promises.
pub fn rows(metadata: &ParquetMetaData) -> u64 {
    u64::try_from(metadata.file_metadata().num_rows()).unwrap_or_default()
}

/// What the footer says about a column in all row groups together.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extremes {
    pub smallest: Option<Value>,
    pub largest: Option<Value>,
    pub nulls: Option<u64>,
}

impl ParquetFile<'_> {
    /// The smallest and the largest value and the missing ones, where every row group tells them.
    pub fn extremes(&self, column: usize) -> PackResult<Extremes> {
        let Some(bounds) = self.bounds(self.schema().field(column).name()) else {
            return Ok(Extremes::default());
        };
        let broken = |error: ArrowError| fail(self.source.name(), &error);
        let parts = bounds.smallest.len();
        let of = |array: &ArrayRef, descending: bool| -> PackResult<Option<Value>> {
            // WHY: a group of only missing values has no bounds, and says so in its count.
            let empty = |part: usize| {
                bounds.nulls.is_valid(part) && bounds.nulls.value(part) == bounds.rows.value(part)
            };
            if parts == 0 || (0..parts).any(|part| array.is_null(part) && !empty(part)) {
                return Ok(None);
            }
            let options = SortOptions::new(descending, false);
            let Ok(order) = sort_to_indices(array, Some(options), Some(1)) else {
                return Ok(None);
            };
            let first = take(array, &order, None).map_err(broken)?;
            cell(first.as_ref(), 0).map(|value| (!value.is_null()).then_some(value))
        };
        Ok(Extremes {
            smallest: of(&bounds.smallest, false)?,
            largest: of(&bounds.largest, true)?,
            nulls: bounds.nulls.iter().sum(),
        })
    }
}
