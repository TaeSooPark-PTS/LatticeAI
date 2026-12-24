//! The action `query`: columns, a condition, groups and an order.

use arrow::array::RecordBatch;
use arrow::datatypes::{Schema, SchemaRef};
use data_parquet::aggregate::{Grouping, Measure};
use data_parquet::filter::Filter;
use data_parquet::order::{By, Sorter};
use data_parquet::schema::{columns, position, Column};
use data_parquet::table::{ReadOptions, Reading, Table};
use data_parquet::value::{self, Rows};
use data_parquet::write::{Format, TableWriter, WriteOptions};
use data_parquet::{Sink, Source};
use lattice_pack_sdk::{Blob, ErrorCode, Host, Outcome, PackError, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Origin;

/// Largest answer in JSON. The message that carries it may have 8 MiB.
const MOST_BYTES: usize = 4 * 1024 * 1024;
/// Largest file; `output_mib` of the manifest is a little more.
pub const MOST_WRITTEN: u64 = 1_024 * 1024 * 1024;

fn default_rows() -> usize {
    200
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueryInput {
    #[serde(default)]
    pub read: ReadOptions,
    /// All columns when it is left out.
    #[serde(default)]
    pub columns: Option<Vec<String>>,
    #[serde(default)]
    pub filter: Option<Value>,
    #[serde(default)]
    pub group_by: Vec<String>,
    #[serde(default)]
    pub aggregates: Vec<Measure>,
    #[serde(default)]
    pub order_by: Vec<By>,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_rows")]
    pub max_rows: usize,
    #[serde(default)]
    pub count_rows: bool,
    #[serde(default)]
    pub export: Option<Export>,
}

/// Writes all rows to a file, besides the ones in the answer.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    pub format: Format,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub options: WriteOptions,
}

#[derive(Serialize)]
struct QueryOutput<'a> {
    columns: Vec<Column>,
    rows: Vec<Value>,
    truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    total_rows: Option<u64>,
    scan: Reading,
    source: Origin<'a>,
}

pub fn query(host: &dyn Host, blob: &Blob, input: &QueryInput) -> PackResult<Outcome> {
    let source = Source::open(host, blob)?;
    let table = Table::open(&source, &input.read)?;
    let schema = table.schema();
    let filter = input
        .filter
        .as_ref()
        .map(|filter| {
            Filter::parse(filter, schema).map_err(|error| {
                let place = format!("/filter{}", error.field.clone().unwrap_or_default());
                error.at(place)
            })
        })
        .transpose()?;
    let grouped = !(input.group_by.is_empty() && input.aggregates.is_empty());
    if grouped && input.columns.is_some() {
        return Err(PackError::invalid(
            "grouped rows have the columns of `group_by` and `aggregates`",
        )
        .at("/columns"));
    }
    let find = |names: &[String]| {
        names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                position(schema, name).map_err(|error| error.at(format!("/columns/{index}")))
            })
            .collect::<PackResult<Vec<usize>>>()
    };
    let shown: Vec<usize> = match &input.columns {
        Some(names) => find(names)?,
        None => (0..schema.fields().len()).collect(),
    };
    if grouped {
        let mut used: Vec<usize> = input
            .group_by
            .iter()
            .chain(
                input
                    .aggregates
                    .iter()
                    .filter_map(|measure| measure.column.as_ref()),
            )
            .filter_map(|name| schema.index_of(name).ok())
            .collect();
        // WHY: a wrong name has to be reported at its own place, which `Grouping` knows.
        drop(Grouping::new(schema, &input.group_by, &input.aggregates)?);
        used.sort_unstable();
        used.dedup();
        let part = schema.project(&used).map_err(internal)?;
        let mut grouping = Grouping::new(&part, &input.group_by, &input.aggregates)?;
        let mut rows = table.rows(&used, filter.as_ref())?;
        while let Some(batch) = rows.read()? {
            grouping.add(&batch)?;
        }
        let result = grouping.finish()?;
        let mut page = Page::new(&result.schema(), result.num_columns(), input)?;
        page.add(result)?;
        page.ended = true;
        return page.finish(input, blob, rows.reading());
    }
    // WHY: rows can be sorted by a column that is not shown.
    let mut needed = shown.clone();
    for (index, by) in input.order_by.iter().enumerate() {
        let column = position(schema, &by.column)
            .map_err(|error| error.at(format!("/order_by/{index}/column")))?;
        if !needed.contains(&column) {
            needed.push(column);
        }
    }
    let mut rows = table.rows(&needed, filter.as_ref())?;
    let mut page = Page::new(rows.schema(), shown.len(), input)?;
    while !page.is_full() {
        let Some(batch) = rows.read()? else {
            page.ended = true;
            break;
        };
        page.add(batch)?;
    }
    page.finish(input, blob, rows.reading())
}

/// The rows of the answer, and those of the file.
struct Page {
    /// The columns that are shown, which are the first ones of what is read.
    schema: Schema,
    sorter: Option<Sorter>,
    rows: Rows,
    offset: usize,
    seen: usize,
    writer: Option<TableWriter>,
    to_the_end: bool,
    ended: bool,
}

impl Page {
    fn new(schema: &SchemaRef, shown: usize, input: &QueryInput) -> PackResult<Self> {
        let sorter = if input.order_by.is_empty() {
            None
        } else {
            // WHY: one row more than is shown tells that there are more.
            let most = input
                .offset
                .saturating_add(input.max_rows)
                .saturating_add(1);
            let most = input.export.is_none().then_some(most);
            Some(Sorter::new(schema.clone(), &input.order_by, most)?)
        };
        let shown: Vec<usize> = (0..shown).collect();
        let schema = schema.project(&shown).map_err(internal)?;
        let writer = input
            .export
            .as_ref()
            .map(|export| {
                let schema = schema.clone().into();
                TableWriter::new(Sink::default(), schema, export.format, &export.options)
                    .map_err(|error| error.at("/export"))
            })
            .transpose()?;
        Ok(Self {
            schema,
            sorter,
            rows: Rows::new(input.max_rows, MOST_BYTES),
            offset: input.offset,
            seen: 0,
            to_the_end: input.count_rows || writer.is_some(),
            writer,
            ended: false,
        })
    }

    fn is_full(&self) -> bool {
        self.sorter.is_none() && !self.to_the_end && self.rows.is_cut()
    }

    fn add(&mut self, batch: RecordBatch) -> PackResult<()> {
        self.seen += batch.num_rows();
        match &mut self.sorter {
            Some(sorter) => sorter.push(batch),
            None => {
                let before = self.seen - batch.num_rows();
                self.show(&batch, before)
            }
        }
    }

    fn show(&mut self, batch: &RecordBatch, before: usize) -> PackResult<()> {
        let shown: Vec<usize> = (0..self.schema.fields().len()).collect();
        let batch = batch.project(&shown).map_err(internal)?;
        for index in self.offset.saturating_sub(before)..batch.num_rows() {
            if self.rows.is_cut() || !self.rows.push(value::row(&batch, index)?) {
                break;
            }
        }
        if let Some(writer) = &mut self.writer {
            writer.write(&batch)?;
            within(writer.written(), "/export")?;
        }
        Ok(())
    }

    fn finish(mut self, input: &QueryInput, blob: &Blob, scan: Reading) -> PackResult<Outcome> {
        if let Some(sorter) = self.sorter.take() {
            self.ended = true;
            let sorted = sorter.finish()?;
            self.show(&sorted, 0)?;
        }
        let truncated = self.rows.is_cut();
        let mut outcome = Outcome::of(&QueryOutput {
            columns: columns(&self.schema),
            rows: self.rows.into_values(),
            truncated,
            total_rows: (self.ended || self.to_the_end || !truncated).then_some(self.seen as u64),
            scan,
            source: Origin::from(blob),
        })?;
        if let (Some(writer), Some(export)) = (self.writer, &input.export) {
            let stem = data_parquet::sink::stem(&blob.name);
            outcome
                .files
                .push(writer.finish(export.name.as_deref().unwrap_or(stem))?);
        }
        Ok(outcome)
    }
}

fn internal(error: impl std::fmt::Display) -> PackError {
    PackError::internal(error.to_string())
}

/// Fails when a file grew too large.
pub fn within(written: u64, place: &str) -> PackResult<()> {
    if written > MOST_WRITTEN {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            "the result is too large for one file; filter it or take fewer columns",
        )
        .at(place));
    }
    Ok(())
}
