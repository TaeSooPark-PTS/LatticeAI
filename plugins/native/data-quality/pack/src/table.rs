//! An input table that is read from start to end as often as needed.

use arrow::array::ArrayRef;
use arrow::compute::cast;
use arrow::datatypes::{DataType, SchemaRef};
use data_parquet::sink::stem;
use data_parquet::{fail, IpcReader, Source};
use lattice_pack_sdk::{Blob, Host, PackError, PackResult, Request};
use serde::Serialize;

pub struct Table<'a> {
    pub name: String,
    source: Source<'a>,
    schema: SchemaRef,
}

/// The file that an answer rests on.
#[derive(Debug, Clone, Serialize)]
pub struct Origin {
    pub file: String,
    pub sha256: String,
}

/// The part of the work that one reading is, for the progress bar.
#[derive(Debug, Clone, Copy)]
pub struct Stage {
    pub from: u32,
    pub to: u32,
}

impl Stage {
    /// Part `index` of `count` equal ones.
    pub fn part(self, index: usize, count: usize) -> Self {
        let at = |index: usize| {
            let width = u64::from(self.to - self.from);
            self.from + (width * index as u64 / count.max(1) as u64) as u32
        };
        Self {
            from: at(index),
            to: at(index + 1),
        }
    }
}

impl<'a> Table<'a> {
    pub fn open(host: &'a dyn Host, blob: &'a Blob, name: String) -> PackResult<Self> {
        let source = Source::open(host, blob)?;
        let schema = IpcReader::open(&source)?.schema();
        Ok(Self {
            name,
            source,
            schema,
        })
    }

    /// The only table in a slot.
    pub fn one(host: &'a dyn Host, request: &'a Request, slot: &str) -> PackResult<Option<Self>> {
        let Some(blob) = request.blobs.iter().find(|blob| blob.slot == slot) else {
            return Ok(None);
        };
        Self::open(host, blob, stem(&blob.name).to_string()).map(Some)
    }

    /// Every table in a slot, called as asked or after its file.
    pub fn all(
        host: &'a dyn Host,
        request: &'a Request,
        slot: &str,
        names: &[String],
    ) -> PackResult<Vec<Self>> {
        let blobs: Vec<&Blob> = request
            .blobs
            .iter()
            .filter(|blob| blob.slot == slot)
            .collect();
        if !names.is_empty() && names.len() != blobs.len() {
            return Err(PackError::invalid(format!(
                "there are {} tables and {} names",
                blobs.len(),
                names.len()
            ))
            .at("/names"));
        }
        let mut tables: Vec<Self> = Vec::new();
        for (index, blob) in blobs.into_iter().enumerate() {
            let name = names
                .get(index)
                .map_or_else(|| stem(&blob.name), String::as_str);
            if tables.iter().any(|table| table.name == name) {
                return Err(PackError::invalid(format!(
                    "two tables are called `{name}`; give them other `names`"
                ))
                .at("/names"));
            }
            tables.push(Self::open(host, blob, name.to_string())?);
        }
        Ok(tables)
    }

    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn origin(&self) -> Origin {
        let blob = self.source.blob();
        Origin {
            file: blob.name.clone(),
            sha256: blob.sha256.to_string(),
        }
    }

    pub fn host(&self) -> &'a dyn Host {
        self.source.host()
    }

    /// Reads the columns from the first row to the last. `each` gets the number of rows before a
    /// batch, and the columns without dictionaries.
    pub fn read(
        &self,
        columns: &[usize],
        stage: Stage,
        each: &mut dyn FnMut(u64, &[ArrayRef]) -> PackResult<()>,
    ) -> PackResult<u64> {
        let before = self.source.bytes_read();
        let mut reader = IpcReader::open(&self.source)?;
        let mut rows = 0;
        while let Some(batch) = reader.read()? {
            let arrays = columns
                .iter()
                .map(|index| plain(batch.column(*index)))
                .collect::<PackResult<Vec<ArrayRef>>>()?;
            each(rows, &arrays)?;
            rows += batch.num_rows() as u64;
            let read = self.source.bytes_read() - before;
            let width = u64::from(stage.to - stage.from);
            let done = width * read.min(self.source.size()) / self.source.size().max(1);
            self.host().progress(stage.from + done as u32, &self.name);
        }
        Ok(rows)
    }
}

impl Table<'_> {
    /// Counts the rows without looking at any column.
    pub fn count(&self, stage: Stage) -> PackResult<u64> {
        self.read(&[], stage, &mut |_, _| Ok(()))
    }
}

/// Unpacks dictionaries and runs.
fn plain(array: &ArrayRef) -> PackResult<ArrayRef> {
    match array.data_type() {
        DataType::Dictionary(_, value) => cast(array, value),
        DataType::RunEndEncoded(_, value) => cast(array, value.data_type()),
        _ => return Ok(array.clone()),
    }
    .map_err(|error| fail("table", &error))
}
