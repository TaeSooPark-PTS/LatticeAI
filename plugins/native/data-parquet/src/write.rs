//! Writes record batches in the formats that the data packs hand out.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use arrow::array::{ArrayRef, RecordBatch, StringArray};
use arrow::csv;
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use arrow::error::ArrowError;
use arrow::ipc::writer::{FileWriter, IpcWriteOptions, StreamWriter};
use arrow::ipc::CompressionType;
use lattice_pack_sdk::{OutputFile, PackError, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::sink::{file_name, Sink};
use crate::value::cell;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Arrow,
    ArrowStream,
    Csv,
    Jsonl,
    Parquet,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Arrow => "arrow",
            Self::ArrowStream => "arrows",
            Self::Csv => "csv",
            Self::Jsonl => "jsonl",
            Self::Parquet => "parquet",
        }
    }

    pub fn media_type(self) -> &'static str {
        match self {
            Self::Arrow => "application/vnd.apache.arrow.file",
            Self::ArrowStream => "application/vnd.apache.arrow.stream",
            Self::Csv => "text/csv",
            Self::Jsonl => "application/x-ndjson",
            Self::Parquet => "application/vnd.apache.parquet",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Compression {
    None,
    Snappy,
    Lz4,
    #[default]
    Zstd,
    Gzip,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WriteOptions {
    /// Between the fields of a CSV file.
    pub delimiter: char,
    pub header: bool,
    /// Marks a CSV file as UTF-8, which Excel needs to show Korean text.
    pub byte_order_mark: bool,
    /// Of Parquet pages, or of Arrow buffers when it is `zstd` or `lz4` and asked for.
    pub compression: Option<Compression>,
    pub row_group_rows: Option<u32>,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self {
            delimiter: ',',
            header: true,
            byte_order_mark: false,
            compression: None,
            row_group_rows: None,
        }
    }
}

/// Writes one table into a [`Sink`].
pub struct TableWriter {
    form: Form,
    format: Format,
    schema: SchemaRef,
    rows: u64,
    counted: Arc<AtomicU64>,
}

enum Form {
    Arrow(Box<FileWriter<Sink>>),
    ArrowStream(Box<StreamWriter<Sink>>),
    Csv(Box<csv::Writer<Sink>>),
    Jsonl(Sink),
    #[cfg(feature = "files")]
    Parquet(Box<parquet::arrow::ArrowWriter<Sink>>),
}

fn broken(error: impl std::fmt::Display) -> PackError {
    PackError::internal(format!("cannot write the result: {error}"))
}

impl TableWriter {
    pub fn new(
        mut sink: Sink,
        schema: SchemaRef,
        format: Format,
        options: &WriteOptions,
    ) -> PackResult<Self> {
        let counted = sink.counter();
        let form = match format {
            Format::Arrow => FileWriter::try_new_with_options(sink, &schema, ipc(options)?)
                .map(|writer| Form::Arrow(Box::new(writer)))
                .map_err(broken)?,
            Format::ArrowStream => StreamWriter::try_new_with_options(sink, &schema, ipc(options)?)
                .map(|writer| Form::ArrowStream(Box::new(writer)))
                .map_err(broken)?,
            Format::Csv => {
                let delimiter = u8::try_from(options.delimiter)
                    .ok()
                    .filter(|c| c.is_ascii() && !matches!(c, b'"' | b'\n' | b'\r'))
                    .ok_or_else(|| {
                        PackError::invalid("the delimiter must be one plain character")
                    })?;
                if options.byte_order_mark {
                    sink.write_all("\u{feff}".as_bytes()).map_err(broken)?;
                }
                let mut writer = csv::WriterBuilder::new()
                    .with_header(options.header)
                    .with_delimiter(delimiter)
                    .build(sink);
                if options.header {
                    let empty = RecordBatch::new_empty(flat_schema(&schema));
                    writer.write(&empty).map_err(broken)?;
                }
                Form::Csv(Box::new(writer))
            }
            Format::Jsonl => Form::Jsonl(sink),
            #[cfg(feature = "files")]
            Format::Parquet => crate::parquet_file::writer(sink, schema.clone(), options)
                .map(|writer| Form::Parquet(Box::new(writer)))?,
            #[cfg(not(feature = "files"))]
            Format::Parquet => {
                return Err(PackError::unsupported("this pack does not write Parquet"));
            }
        };
        Ok(Self {
            form,
            format,
            schema,
            rows: 0,
            counted,
        })
    }

    pub fn rows(&self) -> u64 {
        self.rows
    }

    /// The size of the file, also once it is finished.
    pub fn counter(&self) -> Arc<AtomicU64> {
        self.counted.clone()
    }

    /// About how large the file is so far.
    pub fn written(&self) -> u64 {
        self.counted.load(Ordering::Relaxed)
    }

    pub fn write(&mut self, batch: &RecordBatch) -> PackResult<()> {
        self.rows += batch.num_rows() as u64;
        match &mut self.form {
            Form::Arrow(writer) => writer.write(batch).map_err(broken),
            Form::ArrowStream(writer) => writer.write(batch).map_err(broken),
            Form::Csv(writer) => writer.write(&flat(batch, &self.schema)?).map_err(broken),
            Form::Jsonl(sink) => write_lines(sink, batch),
            #[cfg(feature = "files")]
            Form::Parquet(writer) => writer.write(batch).map_err(broken),
        }
    }

    /// Ends the file and names it after `stem`.
    pub fn finish(self, stem: &str) -> PackResult<OutputFile> {
        let sink = match self.form {
            Form::Arrow(mut writer) => {
                writer.finish().map_err(broken)?;
                writer.into_inner().map_err(broken)?
            }
            Form::ArrowStream(mut writer) => {
                writer.finish().map_err(broken)?;
                writer.into_inner().map_err(broken)?
            }
            Form::Csv(writer) => writer.into_inner(),
            Form::Jsonl(sink) => sink,
            #[cfg(feature = "files")]
            Form::Parquet(writer) => writer.into_inner().map_err(broken)?,
        };
        sink.finish(
            &file_name(stem, self.format.extension()),
            self.format.media_type(),
        )
    }
}

fn ipc(options: &WriteOptions) -> PackResult<IpcWriteOptions> {
    let compression = match options.compression {
        None | Some(Compression::None) => None,
        Some(Compression::Zstd) => Some(CompressionType::ZSTD),
        Some(Compression::Lz4) => Some(CompressionType::LZ4_FRAME),
        Some(_) => {
            return Err(PackError::invalid(
                "Arrow files are compressed with `zstd`, `lz4` or `none`",
            ))
        }
    };
    IpcWriteOptions::default()
        .try_with_compression(compression)
        .map_err(broken)
}

/// One JSON object per row, with its fields in column order.
fn write_lines(sink: &mut Sink, batch: &RecordBatch) -> PackResult<()> {
    let schema = batch.schema();
    let names: Vec<Value> = schema
        .fields()
        .iter()
        .map(|field| Value::from(field.name().as_str()))
        .collect();
    let mut line = Vec::new();
    for row in 0..batch.num_rows() {
        line.clear();
        for (index, (name, column)) in names.iter().zip(batch.columns()).enumerate() {
            line.push(if index == 0 { b'{' } else { b',' });
            serde_json::to_writer(&mut line, name).map_err(broken)?;
            line.push(b':');
            serde_json::to_writer(&mut line, &cell(column.as_ref(), row)?).map_err(broken)?;
        }
        line.extend_from_slice(if names.is_empty() { b"{}\n" } else { b"}\n" });
        sink.write_all(&line).map_err(broken)?;
    }
    Ok(())
}

/// True for types that one CSV field can hold as Arrow writes them.
fn is_flat(data_type: &DataType) -> bool {
    match data_type {
        DataType::Dictionary(_, value) => is_flat(value),
        DataType::Binary
        | DataType::LargeBinary
        | DataType::BinaryView
        | DataType::FixedSizeBinary(_) => false,
        other => !other.is_nested(),
    }
}

fn flat_schema(schema: &Schema) -> SchemaRef {
    let fields: Vec<Field> = schema
        .fields()
        .iter()
        .map(|field| {
            if is_flat(field.data_type()) {
                field.as_ref().clone()
            } else {
                Field::new(field.name(), DataType::Utf8, true)
            }
        })
        .collect();
    Arc::new(Schema::new(fields))
}

/// Nested values become JSON text and bytes become base64, because CSV has neither.
fn flat(batch: &RecordBatch, schema: &Schema) -> PackResult<RecordBatch> {
    let columns = batch
        .columns()
        .iter()
        .map(|column| {
            if is_flat(column.data_type()) {
                return Ok(column.clone());
            }
            let texts = (0..column.len())
                .map(|row| {
                    Ok(match cell(column.as_ref(), row)? {
                        Value::Null => None,
                        Value::String(text) => Some(text),
                        other => Some(other.to_string()),
                    })
                })
                .collect::<PackResult<Vec<Option<String>>>>()?;
            Ok(Arc::new(StringArray::from(texts)) as ArrayRef)
        })
        .collect::<PackResult<Vec<_>>>()?;
    RecordBatch::try_new(flat_schema(schema), columns)
        .map_err(|error: ArrowError| PackError::internal(error.to_string()))
}

#[cfg(test)]
mod tests {
    use arrow::array::{Int32Array, ListArray};
    use arrow::datatypes::Int32Type;
    use lattice_pack_sdk::Content;

    use super::*;

    fn batch() -> Result<RecordBatch, ArrowError> {
        let items =
            ListArray::from_iter_primitive::<Int32Type, _, _>([Some([Some(1), Some(2)]), None]);
        RecordBatch::try_from_iter([
            (
                "이름",
                Arc::new(StringArray::from(vec!["가, \"나\"", "=1"])) as ArrayRef,
            ),
            ("n", Arc::new(Int32Array::from(vec![Some(1), None])) as _),
            ("items", Arc::new(items) as _),
        ])
    }

    fn text(format: Format, options: &WriteOptions) -> Result<String, Box<dyn std::error::Error>> {
        let batch = batch()?;
        let mut writer = TableWriter::new(Sink::default(), batch.schema(), format, options)?;
        writer.write(&batch)?;
        assert_eq!(writer.rows(), 2);
        match writer.finish("표")?.content {
            Content::Inline(bytes) => Ok(String::from_utf8(bytes.0)?),
            Content::File(_) => Err("not small".into()),
        }
    }

    #[test]
    fn csv_quotes_and_flattens() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            text(Format::Csv, &WriteOptions::default())?,
            "이름,n,items\n\"가, \"\"나\"\"\",1,\"[1,2]\"\n=1,,\n"
        );
        let excel = WriteOptions {
            delimiter: '\t',
            byte_order_mark: true,
            header: false,
            ..WriteOptions::default()
        };
        assert_eq!(
            text(Format::Csv, &excel)?,
            "\u{feff}\"가, \"\"나\"\"\"\t1\t[1,2]\n=1\t\t\n"
        );
        let wrong = WriteOptions {
            delimiter: '"',
            ..WriteOptions::default()
        };
        assert!(text(Format::Csv, &wrong).is_err());
        Ok(())
    }

    #[test]
    fn jsonl_keeps_types_and_nulls() -> Result<(), Box<dyn std::error::Error>> {
        assert_eq!(
            text(Format::Jsonl, &WriteOptions::default())?,
            "{\"이름\":\"가, \\\"나\\\"\",\"n\":1,\"items\":[1,2]}\n{\"이름\":\"=1\",\"n\":null,\"items\":null}\n"
        );
        Ok(())
    }
}
