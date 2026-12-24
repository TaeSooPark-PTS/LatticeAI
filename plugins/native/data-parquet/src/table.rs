//! One way to read a table, whatever file it comes from.

use std::sync::Arc;

use arrow::array::{RecordBatch, RecordBatchOptions};
use arrow::compute::filter_record_batch;
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use lattice_pack_sdk::{Host, PackError, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::convert::{convert, OnError};
use crate::csv_file::{CsvFile, CsvOptions, CsvRows};
use crate::error::fail;
use crate::filter::Filter;
use crate::ipc::{is_ipc, IpcReader};
use crate::jsonl_file::{is_json, JsonFile, JsonRows};
use crate::parquet_file::{is_parquet, ParquetFile, Scan, Skipped};
use crate::schema::{distinct_names, parse_type, position};
use crate::source::Source;
use crate::text;
use crate::write::Format;

/// How to read files that do not describe themselves.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReadOptions {
    pub format: Option<Format>,
    pub encoding: Option<String>,
    pub delimiter: Option<char>,
    pub header: Option<bool>,
    pub null_values: Vec<String>,
    /// Types by column name, in place of the ones that were found.
    pub types: Map<String, Value>,
    pub on_error: OnError,
}

/// A table in a file.
pub struct Table<'a> {
    source: &'a Source<'a>,
    form: Form<'a>,
    schema: SchemaRef,
    on_error: OnError,
}

pub enum Form<'a> {
    Ipc { file: bool },
    Parquet(Box<ParquetFile<'a>>),
    Csv(Box<CsvFile<'a>>),
    Json(Box<JsonFile<'a>>),
}

/// How a file was read, for an answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Reading {
    pub bytes: u64,
    pub bytes_read: u64,
    /// The file lies in the sandbox and its bytes were used where they are.
    pub mapped: bool,
    #[serde(flatten)]
    pub skipped: Skipped,
    pub rows_matched: u64,
    /// Values that were not of their type and became missing.
    #[serde(skip_serializing_if = "is_zero")]
    pub values_lost: u64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub characters_lost: bool,
}

fn is_zero(count: &u64) -> bool {
    *count == 0
}

impl<'a> Table<'a> {
    pub fn open(source: &'a Source<'a>, options: &ReadOptions) -> PackResult<Self> {
        let format = match options.format {
            Some(format) => format,
            None => detect(source, options)?,
        };
        let form = match format {
            Format::Parquet => Form::Parquet(Box::new(ParquetFile::open(source)?)),
            Format::Arrow | Format::ArrowStream => Form::Ipc {
                file: source.head(6)?.starts_with(b"ARROW1"),
            },
            Format::Csv => {
                let options = CsvOptions {
                    encoding: options.encoding.clone(),
                    delimiter: options.delimiter,
                    header: options.header,
                    null_values: options.null_values.clone(),
                    all_text: false,
                };
                Form::Csv(Box::new(CsvFile::open(source, &options)?))
            }
            Format::Jsonl => {
                let encoding = options.encoding.as_deref();
                Form::Json(Box::new(JsonFile::open(source, encoding)?))
            }
        };
        let own = match &form {
            Form::Ipc { .. } => IpcReader::open(source)?.schema(),
            Form::Parquet(file) => file.schema().clone(),
            Form::Csv(file) => file.schema().clone(),
            Form::Json(file) => file.schema().clone(),
        };
        let schema = typed(&distinct_names(&own), &options.types)?;
        Ok(Self {
            source,
            form,
            schema: Arc::new(schema),
            on_error: options.on_error,
        })
    }

    pub fn source(&self) -> &'a Source<'a> {
        self.source
    }

    pub fn form(&self) -> &Form<'a> {
        &self.form
    }

    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn format(&self) -> Format {
        match &self.form {
            Form::Ipc { file: true } => Format::Arrow,
            Form::Ipc { file: false } => Format::ArrowStream,
            Form::Parquet(_) => Format::Parquet,
            Form::Csv(_) => Format::Csv,
            Form::Json(_) => Format::Jsonl,
        }
    }

    /// The number of rows when the file itself tells it.
    pub fn known_rows(&self) -> Option<u64> {
        match &self.form {
            Form::Parquet(file) => Some(crate::parquet_file::rows(file.metadata())),
            Form::Csv(file) if file.whole => Some(file.looked_at),
            Form::Json(file) if file.whole => Some(file.looked_at),
            _ => None,
        }
    }

    /// Reads these columns of the rows that meet the condition.
    pub fn rows(&self, columns: &[usize], filter: Option<&Filter>) -> PackResult<TableRows<'a>> {
        let mut needed = columns.to_vec();
        let mut tested: Vec<usize> = filter
            .map(Filter::tests)
            .unwrap_or_default()
            .iter()
            .map(|test| test.column)
            .filter(|column| !columns.contains(column))
            .collect();
        tested.sort_unstable();
        tested.dedup();
        needed.extend(tested);
        let mut filter = filter.cloned();
        let rows = match &self.form {
            Form::Ipc { .. } => Rows::Ipc(Box::new(IpcReader::open(self.source)?)),
            Form::Parquet(file) => {
                // WHY: what the file says about its values holds only in their own type.
                let retyped = filter.as_ref().is_some_and(|filter| {
                    filter.tests().iter().any(|test| {
                        file.schema().field(test.column).data_type()
                            != self.schema.field(test.column).data_type()
                    })
                });
                if retyped {
                    Rows::Parquet(Box::new(file.scan(&needed, None)?))
                } else {
                    needed.truncate(columns.len());
                    Rows::Parquet(Box::new(file.scan(columns, filter.take().as_ref())?))
                }
            }
            Form::Csv(file) => {
                Rows::Csv(Box::new(file.rows(&self.schema, &needed, self.on_error)?))
            }
            Form::Json(file) => {
                Rows::Json(Box::new(file.rows(&self.schema, &needed, self.on_error)?))
            }
        };
        let broken = |error| fail(self.source.name(), &error);
        Ok(TableRows {
            source: self.source,
            rows,
            full: Arc::new(self.schema.project(&needed).map_err(broken)?),
            schema: Arc::new(self.schema.project(columns).map_err(broken)?),
            needed,
            filter,
            on_error: self.on_error,
            read: 0,
            matched: 0,
            lost: 0,
        })
    }
}

fn detect(source: &Source<'_>, options: &ReadOptions) -> PackResult<Format> {
    let head = source.head(8)?;
    if is_parquet(&head) {
        return Ok(Format::Parquet);
    }
    if is_ipc(&head) {
        return Ok(Format::Arrow);
    }
    for (magic, kind) in [
        (&b"PK\x03\x04"[..], "a ZIP or Office file"),
        (b"\x1f\x8b", "compressed with gzip"),
        (b"\x28\xb5\x2f\xfd", "compressed with zstd"),
        (b"%PDF", "a PDF"),
        (b"\xd0\xcf\x11\xe0", "an old Office file"),
        (b"SQLite f", "an SQLite database"),
    ] {
        if head.starts_with(magic) {
            return Err(PackError::unsupported(format!(
                "`{}` is {kind}",
                source.name()
            )));
        }
    }
    let encoding = text::encoding(source, options.encoding.as_deref())?;
    let start = text::sample(source, encoding, 4096)?;
    Ok(if is_json(&start) {
        Format::Jsonl
    } else {
        Format::Csv
    })
}

/// The schema with the types that a caller asked for.
fn typed(schema: &Schema, types: &Map<String, Value>) -> PackResult<Schema> {
    let mut fields: Vec<Field> = schema.fields().iter().map(|f| f.as_ref().clone()).collect();
    for (name, wanted) in types {
        let place = |error: PackError| error.at(format!("/types/{name}"));
        let column = position(schema, name).map_err(place)?;
        let wanted = wanted
            .as_str()
            .ok_or_else(|| place(PackError::invalid("a type is a text such as `int64`")))?;
        let wanted = parse_type(wanted).map_err(place)?;
        fields[column] = fields[column]
            .clone()
            .with_data_type(wanted)
            .with_nullable(true);
    }
    Ok(Schema::new_with_metadata(fields, schema.metadata().clone()))
}

enum Rows<'a> {
    Ipc(Box<IpcReader<'a>>),
    Parquet(Box<Scan<'a>>),
    Csv(Box<CsvRows<'a>>),
    Json(Box<JsonRows<'a>>),
}

/// The rows of [`Table::rows`].
pub struct TableRows<'a> {
    source: &'a Source<'a>,
    rows: Rows<'a>,
    /// The asked columns and those that only the condition needs.
    full: SchemaRef,
    schema: SchemaRef,
    needed: Vec<usize>,
    filter: Option<Filter>,
    on_error: OnError,
    read: u64,
    matched: u64,
    lost: u64,
}

impl TableRows<'_> {
    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn host(&self) -> &dyn Host {
        self.source.host()
    }

    /// The next rows that meet the condition. A batch may be empty.
    pub fn read(&mut self) -> PackResult<Option<RecordBatch>> {
        let broken = |error| fail(self.source.name(), &error);
        let batch = match &mut self.rows {
            Rows::Ipc(rows) => match rows.read()? {
                Some(batch) => Some(batch.project(&self.needed).map_err(broken)?),
                None => None,
            },
            Rows::Parquet(rows) => rows.read()?,
            Rows::Csv(rows) => rows.read()?,
            Rows::Json(rows) => rows.read()?,
        };
        let Some(batch) = batch else {
            return Ok(None);
        };
        let mut batch = self.retyped(&batch)?;
        self.read += batch.num_rows() as u64;
        if let Some(filter) = &self.filter {
            let needed = &self.needed;
            let place = |column: usize| needed.iter().position(|c| *c == column).unwrap_or(0);
            let selected = filter.select(&batch, &place).map_err(broken)?;
            batch = filter_record_batch(&batch, &selected).map_err(broken)?;
        }
        self.matched += batch.num_rows() as u64;
        let kept: Vec<usize> = (0..self.schema.fields().len()).collect();
        batch.project(&kept).map(Some).map_err(broken)
    }

    fn retyped(&mut self, batch: &RecordBatch) -> PackResult<RecordBatch> {
        let mut columns = Vec::with_capacity(batch.num_columns());
        for (column, field) in batch.columns().iter().zip(self.full.fields()) {
            let first = self.read + 1;
            let to = field.data_type();
            let plain = match (column.data_type(), to) {
                (DataType::Dictionary(_, value), to) if column.data_type() != to => {
                    convert(column, value, field.name(), first, self.on_error)?.0
                }
                _ => column.clone(),
            };
            let (made, lost) = convert(&plain, to, field.name(), first, self.on_error)?;
            self.lost += lost;
            columns.push(made);
        }
        let options = RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
        RecordBatch::try_new_with_options(self.full.clone(), columns, &options)
            .map_err(|error| fail(self.source.name(), &error))
    }

    pub fn reading(&self) -> Reading {
        let (skipped, lost, broken) = match &self.rows {
            Rows::Ipc(_) => (Skipped::default(), 0, false),
            Rows::Parquet(rows) => (rows.skipped, 0, false),
            Rows::Csv(rows) => (Skipped::default(), rows.lost, rows.is_broken()),
            Rows::Json(rows) => (Skipped::default(), rows.lost, rows.is_broken()),
        };
        Reading {
            bytes: self.source.size(),
            bytes_read: self.source.bytes_read(),
            mapped: self.source.is_mapped(),
            skipped,
            rows_matched: self.matched,
            values_lost: lost + self.lost,
            characters_lost: broken,
        }
    }
}
