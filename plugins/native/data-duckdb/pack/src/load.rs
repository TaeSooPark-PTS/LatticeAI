//! Brings Arrow tables into the database.

use std::collections::HashSet;
use std::sync::Arc;

use arrow::array::{ArrayRef, RecordBatch};
use arrow::compute::cast;
use arrow::datatypes::{DataType, Field, Schema, TimeUnit};
use data_parquet::schema::distinct_names;
use data_parquet::sink::stem;
use data_parquet::{error::stopped, IpcReader, Source};
use duckdb::Connection;
use lattice_pack_sdk::{Blob, Host, PackError, PackResult, Request};

use crate::engine::quoted;
use crate::failure::Failure;

const SLOT: &str = "tables";

/// An input table and the name that SQL calls it by.
pub struct Wanted<'a> {
    pub name: String,
    pub blob: &'a Blob,
}

/// A table in the database.
#[derive(Debug, Clone)]
pub struct Table {
    pub name: String,
    pub file: String,
    pub sha256: String,
    pub rows: u64,
    pub schema: Arc<Schema>,
}

impl Table {
    pub fn is(&self, wanted: &Wanted<'_>) -> bool {
        self.name == wanted.name && self.sha256 == wanted.blob.sha256
    }

    pub fn column(&self, name: &str) -> PackResult<&Field> {
        data_parquet::schema::position(&self.schema, name).map(|index| self.schema.field(index))
    }
}

/// Names the input tables: as asked, or after their files.
pub fn wanted<'a>(request: &'a Request, names: &[String]) -> PackResult<Vec<Wanted<'a>>> {
    let blobs: Vec<&Blob> = request
        .blobs
        .iter()
        .filter(|blob| blob.slot == SLOT)
        .collect();
    if !names.is_empty() && names.len() != blobs.len() {
        return Err(PackError::invalid(format!(
            "there are {} tables and {} names",
            blobs.len(),
            names.len()
        ))
        .at("/names"));
    }
    let mut seen = HashSet::new();
    blobs
        .into_iter()
        .enumerate()
        .map(|(index, blob)| {
            let name = match names.get(index) {
                Some(name) => {
                    if !seen.insert(name.to_lowercase()) {
                        return Err(
                            PackError::invalid(format!("two tables are called `{name}`"))
                                .at(format!("/names/{index}")),
                        );
                    }
                    name.clone()
                }
                None => {
                    let base = identifier(stem(&blob.name));
                    let mut name = base.clone();
                    let mut count = 1;
                    while !seen.insert(name.to_lowercase()) {
                        count += 1;
                        name = format!("{base}_{count}");
                    }
                    name
                }
            };
            Ok(Wanted { name, blob })
        })
        .collect()
}

/// A name that SQL reads without quotes, close to the name of the file.
fn identifier(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .take(63)
        .collect();
    let clean = clean.trim_matches('_');
    match clean.chars().next() {
        None => "table_1".into(),
        Some(first) if first.is_numeric() => format!("t_{clean}"),
        Some(_) => clean.into(),
    }
}

/// Loads every table. Stops between batches when the caller asks for it.
pub fn load(
    host: &dyn Host,
    connection: &Connection,
    wanted: Vec<Wanted<'_>>,
) -> PackResult<Vec<Table>> {
    let total: u64 = wanted.iter().map(|table| table.blob.size).sum();
    let mut done = 0;
    wanted
        .into_iter()
        .map(|table| {
            let size = table.blob.size;
            let loaded = load_one(host, connection, table, done, total)?;
            done += size;
            Ok(loaded)
        })
        .collect()
}

fn load_one(
    host: &dyn Host,
    connection: &Connection,
    wanted: Wanted<'_>,
    before: u64,
    total: u64,
) -> PackResult<Table> {
    let source = Source::open(host, wanted.blob)?;
    let mut reader = IpcReader::open(&source)?;
    let schema = Arc::new(accepted(&distinct_names(&reader.schema()), source.name())?);
    let duck = |error: duckdb::Error| PackError::from(Failure::from(error));
    connection
        .execute_batch(&create(&wanted.name, &schema))
        .map_err(duck)?;
    let mut rows = 0;
    if !schema.fields().is_empty() {
        let mut appender = connection.appender(&wanted.name).map_err(duck)?;
        while let Some(batch) = reader.read()? {
            rows += batch.num_rows() as u64;
            appender
                .append_record_batch(convert(&batch, &schema, source.name())?)
                .map_err(duck)?;
            appender.flush().map_err(duck)?;
            let read = before + source.bytes_read().min(source.size());
            host.progress(
                (read * 1_000 / total.max(1)).min(1_000) as u32,
                source.name(),
            );
            if host.cancelled() {
                return Err(stopped());
            }
        }
    }
    Ok(Table {
        name: wanted.name,
        file: wanted.blob.name.clone(),
        sha256: wanted.blob.sha256.clone(),
        rows,
        schema,
    })
}

/// The schema with every type that DuckDB lacks replaced by the closest one it has.
fn accepted(schema: &Schema, file: &str) -> PackResult<Schema> {
    let fields = schema
        .fields()
        .iter()
        .map(|field| {
            let data_type = closest(field.data_type()).ok_or_else(|| {
                PackError::unsupported(format!(
                    "`{file}`: SQL has no type for column `{}` ({})",
                    field.name(),
                    data_parquet::value::type_name(field.data_type())
                ))
            })?;
            Ok(Field::new(field.name(), data_type, true))
        })
        .collect::<PackResult<Vec<Field>>>()?;
    Ok(Schema::new(fields))
}

fn closest(data_type: &DataType) -> Option<DataType> {
    let item = |field: &Arc<Field>| {
        closest(field.data_type()).map(|of| Arc::new(Field::new(field.name(), of, true)))
    };
    Some(match data_type {
        DataType::Boolean
        | DataType::Int8
        | DataType::Int16
        | DataType::Int32
        | DataType::Int64
        | DataType::UInt8
        | DataType::UInt16
        | DataType::UInt32
        | DataType::UInt64
        | DataType::Float32
        | DataType::Float64
        | DataType::Date32
        | DataType::Timestamp(..)
        | DataType::Utf8
        | DataType::Binary => data_type.clone(),
        DataType::Null => DataType::Int8,
        DataType::Float16 => DataType::Float32,
        DataType::Date64 => DataType::Timestamp(TimeUnit::Millisecond, None),
        DataType::Time32(_) | DataType::Time64(_) => DataType::Time64(TimeUnit::Microsecond),
        DataType::LargeUtf8 | DataType::Utf8View => DataType::Utf8,
        DataType::LargeBinary | DataType::BinaryView | DataType::FixedSizeBinary(_) => {
            DataType::Binary
        }
        DataType::Decimal32(precision, scale)
        | DataType::Decimal64(precision, scale)
        | DataType::Decimal128(precision, scale)
            if *scale >= 0 =>
        {
            DataType::Decimal128(*precision, *scale)
        }
        DataType::Decimal256(precision, scale) if *precision <= 38 && *scale >= 0 => {
            DataType::Decimal128(*precision, *scale)
        }
        DataType::Decimal32(..)
        | DataType::Decimal64(..)
        | DataType::Decimal128(..)
        | DataType::Decimal256(..) => DataType::Float64,
        DataType::Duration(_) => DataType::Interval(arrow::datatypes::IntervalUnit::MonthDayNano),
        DataType::Interval(_) => DataType::Interval(arrow::datatypes::IntervalUnit::MonthDayNano),
        DataType::Dictionary(_, value) => closest(value)?,
        DataType::RunEndEncoded(_, value) => closest(value.data_type())?,
        DataType::List(of)
        | DataType::LargeList(of)
        | DataType::ListView(of)
        | DataType::LargeListView(of)
        | DataType::FixedSizeList(of, _) => DataType::List(item(of)?),
        DataType::Struct(fields) if !fields.is_empty() => {
            DataType::Struct(fields.iter().map(item).collect::<Option<Vec<_>>>()?.into())
        }
        _ => return None,
    })
}

fn convert(batch: &RecordBatch, schema: &Arc<Schema>, file: &str) -> PackResult<RecordBatch> {
    let columns = batch
        .columns()
        .iter()
        .zip(schema.fields())
        .map(|(column, field)| {
            if column.data_type() == field.data_type() {
                Ok(column.clone())
            } else {
                cast(column, field.data_type())
            }
        })
        .collect::<Result<Vec<ArrayRef>, _>>()
        .map_err(|error| data_parquet::fail(file, &error))?;
    RecordBatch::try_new(schema.clone(), columns).map_err(|error| data_parquet::fail(file, &error))
}

fn create(name: &str, schema: &Schema) -> String {
    let columns: Vec<String> = schema
        .fields()
        .iter()
        .map(|field| format!("{} {}", quoted(field.name()), sql_type(field.data_type())))
        .collect();
    let columns = if columns.is_empty() {
        "\"empty\" BOOLEAN".to_string()
    } else {
        columns.join(", ")
    };
    format!("CREATE TABLE {} ({columns})", quoted(name))
}

/// Name in SQL of a type that [`closest`] returns.
fn sql_type(data_type: &DataType) -> String {
    match data_type {
        DataType::Boolean => "BOOLEAN".into(),
        DataType::Int8 => "TINYINT".into(),
        DataType::Int16 => "SMALLINT".into(),
        DataType::Int32 => "INTEGER".into(),
        DataType::Int64 => "BIGINT".into(),
        DataType::UInt8 => "UTINYINT".into(),
        DataType::UInt16 => "USMALLINT".into(),
        DataType::UInt32 => "UINTEGER".into(),
        DataType::UInt64 => "UBIGINT".into(),
        DataType::Float32 => "FLOAT".into(),
        DataType::Float64 => "DOUBLE".into(),
        DataType::Decimal128(precision, scale) => format!("DECIMAL({precision},{scale})"),
        DataType::Date32 => "DATE".into(),
        DataType::Time64(_) => "TIME".into(),
        DataType::Timestamp(_, Some(_)) => "TIMESTAMPTZ".into(),
        DataType::Timestamp(TimeUnit::Second, None) => "TIMESTAMP_S".into(),
        DataType::Timestamp(TimeUnit::Millisecond, None) => "TIMESTAMP_MS".into(),
        DataType::Timestamp(TimeUnit::Nanosecond, None) => "TIMESTAMP_NS".into(),
        DataType::Timestamp(..) => "TIMESTAMP".into(),
        DataType::Interval(_) => "INTERVAL".into(),
        DataType::Binary => "BLOB".into(),
        DataType::List(of) => format!("{}[]", sql_type(of.data_type())),
        DataType::Struct(fields) => {
            let fields: Vec<String> = fields
                .iter()
                .map(|field| format!("{} {}", quoted(field.name()), sql_type(field.data_type())))
                .collect();
            format!("STRUCT({})", fields.join(", "))
        }
        _ => "VARCHAR".into(),
    }
}
