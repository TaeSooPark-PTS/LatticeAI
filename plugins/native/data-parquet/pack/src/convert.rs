//! The action `convert`: one or more files into one file of another format.

use std::sync::Arc;

use arrow::array::{new_null_array, ArrayRef, RecordBatch, RecordBatchOptions};
use arrow::compute::filter_record_batch;
use arrow::datatypes::{Field, Schema, SchemaRef};
use data_parquet::convert::{common, convert as retype, OnError};
use data_parquet::filter::Filter;
use data_parquet::schema::{columns, position, Column};
use data_parquet::table::{ReadOptions, Reading, Table};
use data_parquet::write::{Format, TableWriter, WriteOptions};
use data_parquet::{Sink, Source};
use lattice_pack_sdk::{Blob, Host, Outcome, PackError, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::query::within;
use crate::Origin;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConvertInput {
    #[serde(default)]
    pub read: ReadOptions,
    pub format: Format,
    #[serde(default)]
    pub options: WriteOptions,
    /// Name of the new file, without its ending.
    #[serde(default)]
    pub name: Option<String>,
    /// All columns when it is left out.
    #[serde(default)]
    pub columns: Option<Vec<Chosen>>,
    #[serde(default)]
    pub filter: Option<Value>,
    /// Adds a column with the name of the file that a row came from.
    #[serde(default)]
    pub file_column: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chosen {
    pub column: String,
    #[serde(default)]
    pub rename: Option<String>,
}

#[derive(Serialize)]
struct ConvertOutput<'a> {
    format: Format,
    rows: u64,
    bytes: u64,
    columns: Vec<Column>,
    inputs: Vec<Converted<'a>>,
}

#[derive(Serialize)]
struct Converted<'a> {
    #[serde(flatten)]
    source: Origin<'a>,
    format: Format,
    /// Columns that this file does not have.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    missing_columns: Vec<String>,
    scan: Reading,
}

fn internal(error: impl std::fmt::Display) -> PackError {
    PackError::internal(error.to_string())
}

pub fn convert(host: &dyn Host, blobs: &[Blob], input: &ConvertInput) -> PackResult<Outcome> {
    let sources = blobs
        .iter()
        .map(|blob| Source::open(host, blob))
        .collect::<PackResult<Vec<Source<'_>>>>()?;
    let tables = sources
        .iter()
        .map(|source| {
            let read = known_types(&input.read, source, sources.len())?;
            Table::open(source, &read)
        })
        .collect::<PackResult<Vec<Table<'_>>>>()?;
    if let Some(unknown) = input.read.types.keys().find(|name| {
        tables
            .iter()
            .all(|table| table.schema().index_of(name).is_err())
    }) {
        return Err(
            PackError::invalid(format!("no file has a column `{unknown}`"))
                .at(format!("/read/types/{unknown}")),
        );
    }
    let union = joined(tables.iter().map(|table| table.schema().as_ref()));
    let chosen: Vec<(usize, String)> = match &input.columns {
        None => union
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .enumerate()
            .collect(),
        Some(chosen) => chosen
            .iter()
            .enumerate()
            .map(|(index, one)| {
                let column = position(&union, &one.column)
                    .map_err(|error| error.at(format!("/columns/{index}/column")))?;
                Ok((
                    column,
                    one.rename.clone().unwrap_or_else(|| one.column.clone()),
                ))
            })
            .collect::<PackResult<_>>()?,
    };
    let mut fields: Vec<Field> = chosen
        .iter()
        .map(|(column, name)| union.field(*column).clone().with_name(name))
        .collect();
    if let Some(name) = &input.file_column {
        fields.push(Field::new(name, arrow::datatypes::DataType::Utf8, false));
    }
    let schema = Arc::new(Schema::new(fields));
    distinct(&schema)?;
    let parse = |schema: &Schema| {
        input
            .filter
            .as_ref()
            .map(|filter| {
                Filter::parse(filter, schema).map_err(|error| {
                    let place = format!("/filter{}", error.field.clone().unwrap_or_default());
                    error.at(place)
                })
            })
            .transpose()
    };
    let filter = parse(&union)?;
    let mut writer = TableWriter::new(
        Sink::default(),
        schema.clone(),
        input.format,
        &input.options,
    )?;
    let total: u64 = blobs.iter().map(|blob| blob.size).sum::<u64>().max(1);
    let mut done = 0;
    let mut inputs = Vec::with_capacity(tables.len());
    for (table, blob) in tables.iter().zip(blobs) {
        let own = table.schema();
        // WHY: a file can leave parts unread only when the condition speaks about its own types.
        let same = filter.as_ref().is_none_or(|filter| {
            filter.tests().iter().all(|test| {
                own.field_with_name(&test.name)
                    .is_ok_and(|field| field.data_type() == union.field(test.column).data_type())
            })
        });
        let mut needed: Vec<usize> = chosen.iter().map(|(column, _)| *column).collect();
        if !same {
            needed.extend(
                filter
                    .iter()
                    .flat_map(Filter::tests)
                    .map(|test| test.column),
            );
        }
        needed.sort_unstable();
        needed.dedup();
        let present: Vec<usize> = needed
            .iter()
            .filter_map(|column| own.index_of(union.field(*column).name()).ok())
            .collect();
        let pushed = if same { parse(own)? } else { None };
        let mut rows = table.rows(&present, pushed.as_ref())?;
        let part = Arc::new(union.project(&needed).map_err(internal)?);
        let mut before = 0;
        while let Some(batch) = rows.read()? {
            let read = table.source().bytes_read().min(blob.size);
            host.progress(
                ((done + read) * 1_000 / total).min(1_000) as u32,
                &blob.name,
            );
            let mut batch = aligned(&batch, &part, before)?;
            before += batch.num_rows() as u64;
            if let (Some(filter), false) = (&filter, same) {
                let place = |column: usize| needed.binary_search(&column).unwrap_or(0);
                let selected = filter.select(&batch, &place).map_err(internal)?;
                batch = filter_record_batch(&batch, &selected).map_err(internal)?;
            }
            if batch.num_rows() == 0 {
                continue;
            }
            let mut made: Vec<ArrayRef> = chosen
                .iter()
                .filter_map(|(column, _)| needed.binary_search(column).ok())
                .map(|place| batch.column(place).clone())
                .collect();
            if input.file_column.is_some() {
                let names = std::iter::repeat_n(Some(blob.name.as_str()), batch.num_rows());
                made.push(Arc::new(names.collect::<arrow::array::StringArray>()));
            }
            let options = RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
            let made = RecordBatch::try_new_with_options(schema.clone(), made, &options);
            writer.write(&made.map_err(internal)?)?;
            within(writer.written(), "/format")?;
        }
        done += blob.size;
        inputs.push(Converted {
            source: Origin::from(blob),
            format: table.format(),
            missing_columns: union
                .fields()
                .iter()
                .filter(|field| own.index_of(field.name()).is_err())
                .map(|field| field.name().clone())
                .collect(),
            scan: rows.reading(),
        });
    }
    let rows = writer.rows();
    let stem = input
        .name
        .as_deref()
        .or_else(|| {
            blobs
                .first()
                .map(|blob| data_parquet::sink::stem(&blob.name))
        })
        .unwrap_or("data");
    let counter = writer.counter();
    let file = writer.finish(stem)?;
    let mut outcome = Outcome::of(&ConvertOutput {
        format: input.format,
        rows,
        bytes: counter.load(std::sync::atomic::Ordering::Relaxed),
        columns: columns(&schema),
        inputs,
    })?;
    outcome.files.push(file);
    Ok(outcome)
}

/// With several files, a type is asked of those that have the column.
fn known_types(read: &ReadOptions, source: &Source<'_>, files: usize) -> PackResult<ReadOptions> {
    let mut read = read.clone();
    if files > 1 && !read.types.is_empty() {
        let types = std::mem::take(&mut read.types);
        let own = Table::open(source, &read)?;
        read.types = types
            .into_iter()
            .filter(|(name, _)| own.schema().index_of(name).is_ok())
            .collect();
    }
    Ok(read)
}

/// All columns of all files, in the order in which they first appear.
fn joined<'a>(schemas: impl Iterator<Item = &'a Schema>) -> SchemaRef {
    let mut fields: Vec<Field> = Vec::new();
    for (index, schema) in schemas.enumerate() {
        for field in &mut fields {
            if schema.index_of(field.name()).is_err() {
                field.set_nullable(true);
            }
        }
        for field in schema.fields() {
            match fields.iter_mut().find(|known| known.name() == field.name()) {
                Some(known) => {
                    known.set_nullable(known.is_nullable() || field.is_nullable());
                    *known = known
                        .clone()
                        .with_data_type(common(known.data_type(), field.data_type()));
                }
                None => {
                    let nullable = field.is_nullable() || index > 0;
                    fields.push(field.as_ref().clone().with_nullable(nullable));
                }
            }
        }
    }
    Arc::new(Schema::new(fields))
}

fn distinct(schema: &Schema) -> PackResult<()> {
    let mut seen = std::collections::HashSet::new();
    match schema
        .fields()
        .iter()
        .find(|field| !seen.insert(field.name()))
    {
        None => Ok(()),
        Some(twice) => Err(PackError::invalid(format!(
            "the new file would have two columns `{}`",
            twice.name()
        ))
        .at("/columns")),
    }
}

/// The batch with the columns and types of `schema`; missing columns hold missing values.
fn aligned(batch: &RecordBatch, schema: &SchemaRef, before: u64) -> PackResult<RecordBatch> {
    let columns = schema
        .fields()
        .iter()
        .map(|field| match batch.column_by_name(field.name()) {
            Some(column) => retype(
                column,
                field.data_type(),
                field.name(),
                before + 1,
                OnError::Fail,
            )
            .map(|(column, _)| column),
            None => Ok(new_null_array(field.data_type(), batch.num_rows())),
        })
        .collect::<PackResult<Vec<ArrayRef>>>()?;
    let options = RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
    RecordBatch::try_new_with_options(schema.clone(), columns, &options).map_err(internal)
}
