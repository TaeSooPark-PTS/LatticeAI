//! What the pack reads, answers and writes, and how little it reads for that.

mod closure;
mod conversions;
mod files;
mod pruning;
mod queries;
mod wire;

use arrow::array::{ArrayRef, RecordBatch};
use data_parquet::testing::{batches_file, content, problem};
use data_parquet::write::{Format, WriteOptions};
use data_parquet_pack::DataParquet;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::{Outcome, PackResult};
use serde_json::Value;

/// A host with one file.
fn host(name: &str, bytes: &[u8]) -> PackResult<MemoryHost> {
    hosts(&[(name, bytes)])
}

fn hosts(files: &[(&str, &[u8])]) -> PackResult<MemoryHost> {
    let host = MemoryHost::for_pack::<DataParquet>()?;
    Ok(files.iter().fold(host, |host, (name, bytes)| {
        host.file("files", name, "application/octet-stream", bytes)
    }))
}

fn run(host: &MemoryHost, action: &str, input: Value) -> PackResult<Value> {
    host.run::<DataParquet>(action, input)
        .map(|outcome| outcome.output)
}

/// The only file of an outcome.
fn file_of(outcome: &Outcome) -> PackResult<Vec<u8>> {
    let [file] = outcome.files.as_slice() else {
        return Err(problem(format!("{} files", outcome.files.len())));
    };
    let bytes = content(&file.content, std::path::Path::new("."))?;
    if let lattice_pack_sdk::Content::File(path) = &file.content {
        std::fs::remove_file(path).map_err(problem)?;
    }
    Ok(bytes)
}

fn batch(columns: Vec<(&str, ArrayRef)>) -> PackResult<RecordBatch> {
    let columns = columns
        .into_iter()
        .map(|(name, column)| (name, column, true));
    RecordBatch::try_from_iter_with_nullable(columns).map_err(problem)
}

/// A Parquet file with row groups of `rows` rows.
fn parquet(batch: RecordBatch, rows: u32) -> PackResult<Vec<u8>> {
    let options = WriteOptions {
        row_group_rows: Some(rows),
        ..WriteOptions::default()
    };
    batches_file(&[batch], Format::Parquet, &options)
}

fn message(result: PackResult<Value>) -> String {
    match result {
        Ok(output) => format!("no error but {output}"),
        Err(error) => format!("{} [{}]", error.message, error.field.unwrap_or_default()),
    }
}
