//! The action `inspect`: what a file holds, mostly from its own description of itself.

use data_parquet::parquet_file::ParquetFile;
use data_parquet::schema::{columns, Column};
use data_parquet::table::{Form, ReadOptions, Reading, Table};
use data_parquet::value::{self, Rows};
use data_parquet::write::Format;
use data_parquet::Source;
use lattice_pack_sdk::{Blob, Host, Outcome, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Origin;

const MOST_BYTES: usize = 2 * 1024 * 1024;
/// Rows of an Arrow file are counted when that takes no copy or little time.
const COUNTED: u64 = 64 * 1024 * 1024;
/// Longest text that stands for the smallest or largest value.
const LONGEST: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InspectInput {
    #[serde(default)]
    pub read: ReadOptions,
    #[serde(default)]
    pub sample_rows: usize,
    /// Smallest and largest values, missing values and sizes of every column.
    #[serde(default)]
    pub statistics: bool,
}

#[derive(Serialize)]
struct InspectOutput<'a> {
    source: Origin<'a>,
    format: Format,
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<u64>,
    columns: Vec<Described>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample: Option<Vec<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<TextForm>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parquet: Option<ParquetForm>,
    scan: Reading,
}

#[derive(Serialize)]
struct Described {
    #[serde(flatten)]
    column: Column,
    #[serde(skip_serializing_if = "Option::is_none")]
    statistics: Option<Statistics>,
}

#[derive(Serialize)]
struct Statistics {
    #[serde(skip_serializing_if = "Option::is_none")]
    smallest: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    largest: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nulls: Option<u64>,
    compressed_bytes: u64,
    uncompressed_bytes: u64,
}

#[derive(Serialize)]
struct TextForm {
    encoding: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    delimiter: Option<char>,
    #[serde(skip_serializing_if = "Option::is_none")]
    header: Option<bool>,
    /// Rows that the types rest on, and whether these were all.
    rows_read: u64,
    complete: bool,
}

#[derive(Serialize)]
struct ParquetForm {
    row_groups: usize,
    largest_row_group_rows: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_by: Option<String>,
    compression: Vec<String>,
    page_index: bool,
}

pub fn inspect(host: &dyn Host, blob: &Blob, input: &InspectInput) -> PackResult<Outcome> {
    let source = Source::open(host, blob)?;
    let table = Table::open(&source, &input.read)?;
    let schema = table.schema();
    let every: Vec<usize> = (0..schema.fields().len()).collect();
    let mut rows = table.rows(&every, None)?;
    let mut sample = Rows::new(input.sample_rows, MOST_BYTES);
    let mut seen = 0;
    let count = table.known_rows().is_none()
        && matches!(table.form(), Form::Ipc { .. })
        && (source.is_mapped() || source.size() <= COUNTED);
    let mut known = table.known_rows();
    while count || sample.len() < input.sample_rows && !sample.is_cut() {
        let Some(batch) = rows.read()? else {
            known = Some(seen);
            break;
        };
        seen += batch.num_rows() as u64;
        for index in 0..batch.num_rows() {
            if sample.len() == input.sample_rows || !sample.push(value::row(&batch, index)?) {
                break;
            }
        }
    }
    let (text, parquet) = match table.form() {
        Form::Csv(file) => (
            Some(TextForm {
                encoding: file.encoding.name(),
                delimiter: Some(file.delimiter.into()),
                header: Some(file.header),
                rows_read: file.looked_at,
                complete: file.whole,
            }),
            None,
        ),
        Form::Json(file) => (
            Some(TextForm {
                encoding: file.encoding.name(),
                delimiter: None,
                header: None,
                rows_read: file.looked_at,
                complete: file.whole,
            }),
            None,
        ),
        Form::Parquet(file) => (None, Some(form(file))),
        Form::Ipc { .. } => (None, None),
    };
    let described = columns(schema)
        .into_iter()
        .enumerate()
        .map(|(index, column)| {
            let statistics = match table.form() {
                Form::Parquet(file) if input.statistics => Some(statistics(file, index)?),
                _ => None,
            };
            Ok(Described { column, statistics })
        })
        .collect::<PackResult<Vec<Described>>>()?;
    Outcome::of(&InspectOutput {
        source: Origin::from(blob),
        format: table.format(),
        rows: known,
        columns: described,
        sample: (input.sample_rows > 0).then(|| sample.into_values()),
        text,
        parquet,
        scan: rows.reading(),
    })
}

fn form(file: &ParquetFile<'_>) -> ParquetForm {
    let metadata = file.metadata();
    let groups = metadata.row_groups();
    let mut compression: Vec<String> = groups
        .iter()
        .flat_map(|group| group.columns())
        .map(|column| {
            let name = format!("{:?}", column.compression()).to_lowercase();
            name.split('(').next().unwrap_or_default().to_string()
        })
        .collect();
    compression.sort_unstable();
    compression.dedup();
    ParquetForm {
        row_groups: groups.len(),
        largest_row_group_rows: groups
            .iter()
            .filter_map(|group| u64::try_from(group.num_rows()).ok())
            .max()
            .unwrap_or_default(),
        created_by: metadata
            .file_metadata()
            .created_by()
            .map(|by| by.chars().take(LONGEST).collect()),
        compression,
        page_index: metadata.page_index().is_some(),
    }
}

fn statistics(file: &ParquetFile<'_>, column: usize) -> PackResult<Statistics> {
    let metadata = file.metadata();
    let parquet = metadata.file_metadata().schema_descr();
    let (mut compressed, mut uncompressed) = (0, 0);
    for group in metadata.row_groups() {
        for (leaf, chunk) in group.columns().iter().enumerate() {
            if parquet.get_column_root_idx(leaf) == column {
                compressed += u64::try_from(chunk.compressed_size()).unwrap_or_default();
                uncompressed += u64::try_from(chunk.uncompressed_size()).unwrap_or_default();
            }
        }
    }
    let known = file.extremes(column)?;
    let short = |value: Value| match value {
        Value::String(text) if text.chars().count() > LONGEST => {
            Value::String(text.chars().take(LONGEST).chain(['…']).collect())
        }
        other => other,
    };
    Ok(Statistics {
        smallest: known.smallest.map(short),
        largest: known.largest.map(short),
        nulls: known.nulls,
        compressed_bytes: compressed,
        uncompressed_bytes: uncompressed,
    })
}
