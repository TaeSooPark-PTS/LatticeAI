//! CSV files: their separator, whether they name their columns, and what their columns hold.

use std::sync::Arc;

use arrow::array::{ArrayRef, AsArray, RecordBatch};
use arrow::csv::reader::{BufReader, Format};
use arrow::csv::ReaderBuilder;
use arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use encoding_rs::{Encoding, EUC_KR, UTF_8};
use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

use crate::convert::{convert, without, Guess, OnError};
use crate::error::fail;
use crate::schema::distinct_names;
use crate::source::Source;
use crate::text::{encoding, sample, Findings, Utf8Reader};

/// Rows of one batch.
const BATCH: usize = 8_192;
/// A file up to this size is read to its end to find the types of its columns.
const WHOLE: u64 = 256 * 1024 * 1024;
/// Of a larger file, this many rows are.
const LEADING: usize = 1_000_000;
const SEPARATORS: [u8; 4] = *b",\t;|";

/// What a caller may say about a CSV file. Everything else is found out.
#[derive(Debug, Clone, Default)]
pub struct CsvOptions {
    pub encoding: Option<String>,
    pub delimiter: Option<char>,
    pub header: Option<bool>,
    /// Texts that stand for a missing value, besides nothing at all.
    pub null_values: Vec<String>,
    /// Keeps every column as text.
    pub all_text: bool,
}

/// A CSV file whose form and schema are known.
pub struct CsvFile<'a> {
    source: &'a Source<'a>,
    pub encoding: &'static Encoding,
    pub delimiter: u8,
    pub header: bool,
    /// Rows that the types rest on.
    pub looked_at: u64,
    /// True when these were all rows.
    pub whole: bool,
    null_values: Vec<String>,
    texts: SchemaRef,
    schema: SchemaRef,
}

impl<'a> CsvFile<'a> {
    pub fn open(source: &'a Source<'a>, options: &CsvOptions) -> PackResult<Self> {
        let found = encoding(source, options.encoding.as_deref())?;
        let file = Self::with_encoding(source, options, found);
        match file {
            // WHY: Korean text can start after the part that the guess looked at.
            Err(error) if found == UTF_8 && options.encoding.is_none() && not_utf8(&error) => {
                Self::with_encoding(source, options, EUC_KR)
            }
            other => other,
        }
    }

    fn with_encoding(
        source: &'a Source<'a>,
        options: &CsvOptions,
        encoding: &'static Encoding,
    ) -> PackResult<Self> {
        let sample = sample(source, encoding, 256 * 1024)?;
        if sample.contains('\0') {
            return Err(PackError::invalid(format!(
                "`{}` is not a text file",
                source.name()
            )));
        }
        let delimiter = match options.delimiter {
            Some(given) => u8::try_from(given)
                .ok()
                .filter(|c| c.is_ascii() && !matches!(c, b'"' | b'\n' | b'\r'))
                .ok_or_else(|| {
                    PackError::invalid("the delimiter must be one plain character").at("/delimiter")
                })?,
            None => separator(&sample),
        };
        let first = first_record(source, &sample, delimiter)?;
        if first.is_empty() {
            return Err(PackError::invalid(format!("`{}` is empty", source.name())));
        }
        let header = options.header.unwrap_or_else(|| is_header(&first));
        let names = |index: usize| {
            let name = if header { first[index].trim() } else { "" };
            Field::new(name, DataType::Utf8, true)
        };
        let texts = Schema::new((0..first.len()).map(names).collect::<Vec<Field>>());
        let texts = Arc::new(distinct_names(&texts));
        let mut file = Self {
            source,
            encoding,
            delimiter,
            header,
            looked_at: 0,
            whole: true,
            null_values: options.null_values.clone(),
            schema: texts.clone(),
            texts,
        };
        if !options.all_text {
            file.guess()?;
        }
        Ok(file)
    }

    fn guess(&mut self) -> PackResult<()> {
        let most = if self.source.size() <= WHOLE {
            usize::MAX
        } else {
            LEADING
        };
        let mut guesses = vec![Guess::default(); self.texts.fields().len()];
        let every: Vec<usize> = (0..guesses.len()).collect();
        let mut rows = self.rows(&self.texts, &every, OnError::Fail)?;
        while let Some(batch) = rows.texts()? {
            for (guess, column) in guesses.iter_mut().zip(batch.columns()) {
                guess.watch(column.as_string());
            }
            self.looked_at += batch.num_rows() as u64;
            if self.looked_at as usize >= most {
                self.whole = false;
                break;
            }
        }
        let fields = self
            .texts
            .fields()
            .iter()
            .zip(&guesses)
            .map(|(field, guess)| Field::new(field.name(), guess.data_type(), true));
        self.schema = Arc::new(Schema::new(fields.collect::<Vec<Field>>()));
        Ok(())
    }

    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    /// Reads these columns in the types of `schema`, which has the names of [`Self::schema`].
    pub fn rows(
        &self,
        schema: &SchemaRef,
        columns: &[usize],
        on_error: OnError,
    ) -> PackResult<CsvRows<'a>> {
        let broken = |error| fail(self.source.name(), &error);
        let text = Utf8Reader::new(self.source, self.encoding)?;
        let findings = text.findings();
        let format = Format::default()
            .with_header(self.header)
            .with_delimiter(self.delimiter)
            .with_truncated_rows(true);
        let mut sorted = columns.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        let reader = ReaderBuilder::new(self.texts.clone())
            .with_format(format)
            .with_batch_size(BATCH)
            .with_projection(sorted.clone())
            .build_buffered(text)
            .map_err(broken)?;
        Ok(CsvRows {
            name: self.source.name(),
            source: self.source,
            reader,
            schema: Arc::new(schema.project(columns).map_err(broken)?),
            order: columns
                .iter()
                .filter_map(|column| sorted.binary_search(column).ok())
                .collect(),
            null_values: self.null_values.clone(),
            on_error,
            read: 0,
            lost: 0,
            findings,
        })
    }
}

fn not_utf8(error: &PackError) -> bool {
    error.code == ErrorCode::InvalidInput && error.message.contains("invalid UTF-8")
}

/// The rows of a CSV file.
pub struct CsvRows<'a> {
    name: &'a str,
    source: &'a Source<'a>,
    reader: BufReader<Utf8Reader<'a>>,
    schema: SchemaRef,
    order: Vec<usize>,
    null_values: Vec<String>,
    on_error: OnError,
    read: u64,
    /// Values that became missing because they were not of their type.
    pub lost: u64,
    findings: Findings,
}

impl CsvRows<'_> {
    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    /// True when some characters could not be read in the encoding.
    pub fn is_broken(&self) -> bool {
        self.findings.is_broken()
    }

    fn texts(&mut self) -> PackResult<Option<RecordBatch>> {
        if self.source.host().cancelled() {
            return Err(crate::error::stopped());
        }
        let Some(batch) = self
            .reader
            .next()
            .transpose()
            .map_err(|e| fail(self.name, &e))?
        else {
            return Ok(None);
        };
        let batch = batch
            .project(&self.order)
            .map_err(|e| fail(self.name, &e))?;
        if self.null_values.is_empty() {
            return Ok(Some(batch));
        }
        let columns: Vec<ArrayRef> = batch
            .columns()
            .iter()
            .map(|column| Arc::new(without(column.as_string(), &self.null_values)) as ArrayRef)
            .collect();
        RecordBatch::try_new(batch.schema(), columns)
            .map(Some)
            .map_err(|error| fail(self.name, &error))
    }

    pub fn read(&mut self) -> PackResult<Option<RecordBatch>> {
        let Some(batch) = self.texts()? else {
            return Ok(None);
        };
        let mut columns = Vec::with_capacity(batch.num_columns());
        for (column, field) in batch.columns().iter().zip(self.schema.fields()) {
            let (made, lost) = convert(
                column,
                field.data_type(),
                field.name(),
                self.read + 1,
                self.on_error,
            )?;
            self.lost += lost;
            columns.push(made);
        }
        self.read += batch.num_rows() as u64;
        let options =
            arrow::array::RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
        RecordBatch::try_new_with_options(self.schema.clone(), columns, &options)
            .map(Some)
            .map_err(|error| fail(self.name, &error))
    }
}

/// The separator that cuts the first records into the same number of fields.
fn separator(sample: &str) -> u8 {
    const RECORDS: usize = 50;
    let mut best = (0, 0, b',');
    for separator in SEPARATORS {
        let mut counts = vec![0_usize];
        let mut quoted = false;
        for byte in sample.bytes() {
            match byte {
                b'"' => quoted = !quoted,
                b'\n' if !quoted => {
                    if counts.len() == RECORDS {
                        break;
                    }
                    counts.push(0);
                }
                _ if byte == separator && !quoted => {
                    if let Some(last) = counts.last_mut() {
                        *last += 1;
                    }
                }
                _ => {}
            }
        }
        let first = counts[0];
        let same = counts.iter().filter(|count| **count == first).count();
        if first > 0 && (same, first) > (best.0, best.1) {
            best = (same, first, separator);
        }
    }
    best.2
}

fn first_record(source: &Source<'_>, sample: &str, delimiter: u8) -> PackResult<Vec<String>> {
    Format::default()
        .with_header(true)
        .with_delimiter(delimiter)
        .infer_schema(sample.as_bytes(), Some(0))
        .map(|(schema, _)| {
            schema
                .fields()
                .iter()
                .map(|field| field.name().clone())
                .collect()
        })
        .map_err(|error| fail(source.name(), &error))
}

/// Names are texts: a first line with a number, a date or nothing but gaps is a row already.
fn is_header(first: &[String]) -> bool {
    let is_name = |text: &String| {
        let mut guess = Guess::default();
        guess.watch(&vec![Some(text.as_str())].into());
        matches!(guess.data_type(), DataType::Utf8)
    };
    first.iter().any(|text| !text.trim().is_empty()) && first.iter().all(is_name)
}

#[cfg(test)]
mod tests {
    use lattice_pack_sdk::Host;
    use serde_json::{json, Value};

    use super::*;
    use crate::source::tests::host;
    use crate::value::{row, type_name};

    type Read = (Vec<(String, String)>, Vec<Value>, String);

    fn read(bytes: &[u8], options: &CsvOptions) -> PackResult<Read> {
        let host = host(&[("a.csv", bytes)])?;
        assert!(!host.cancelled());
        let request = host.request("sum", json!({}));
        let source = Source::open(&host, &request.blobs[0])?;
        let file = CsvFile::open(&source, options)?;
        let schema = file.schema().clone();
        let columns: Vec<usize> = (0..schema.fields().len()).collect();
        let mut rows = file.rows(&schema, &columns, OnError::Fail)?;
        let mut values = Vec::new();
        while let Some(batch) = rows.read()? {
            for index in 0..batch.num_rows() {
                values.push(row(&batch, index)?);
            }
        }
        let types = schema
            .fields()
            .iter()
            .map(|field| (field.name().clone(), type_name(field.data_type())))
            .collect();
        let form = format!(
            "{}{}{}",
            file.encoding.name(),
            file.delimiter as char,
            file.header
        );
        Ok((types, values, form))
    }

    #[test]
    fn finds_out_the_form_of_a_file() -> PackResult<()> {
        let text = "이름;금액;날짜;전화\r\n\"김;하늘\";1,200;2024.01.02;01012345678\r\n이솔;;2024/02/03;\r\n";
        let (types, rows, form) = read(&EUC_KR.encode(text).0, &CsvOptions::default())?;
        assert_eq!(form, "EUC-KR;true");
        let kinds: Vec<&str> = types.iter().map(|(_, kind)| kind.as_str()).collect();
        assert_eq!(kinds, ["string", "int64", "date", "string"]);
        assert_eq!(
            rows,
            [
                json!(["김;하늘", 1200, "2024-01-02", "01012345678"]),
                json!(["이솔", null, "2024-02-03", null])
            ]
        );
        Ok(())
    }

    #[test]
    fn a_file_without_names_and_with_short_rows() -> PackResult<()> {
        let (types, rows, form) = read(b"1\t2.5\ta\n2\n", &CsvOptions::default())?;
        assert_eq!(form, "UTF-8\tfalse");
        assert_eq!(types[2], ("column_3".to_string(), "string".to_string()));
        assert_eq!(rows, [json!([1, 2.5, "a"]), json!([2, null, null])]);
        assert!(read(b"a,b\n1,2,3\n", &CsvOptions::default()).is_err());
        assert!(read(b"", &CsvOptions::default()).is_err());
        assert!(read(b"\0\x01\x02\0\0\0\x07", &CsvOptions::default()).is_err());
        Ok(())
    }

    #[test]
    fn korean_text_late_in_the_file_is_found() -> PackResult<()> {
        let mut bytes = b"id,name\n".to_vec();
        for n in 0..60_000 {
            bytes.extend_from_slice(format!("{n},abc\n").as_bytes());
        }
        bytes.extend_from_slice(b"60000,\xb0\xa1\n");
        let (_, rows, form) = read(&bytes, &CsvOptions::default())?;
        assert_eq!(form, "EUC-KR,true");
        assert_eq!(rows.last(), Some(&json!([60_000, "가"])));
        Ok(())
    }

    #[test]
    fn what_the_caller_says_wins() -> PackResult<()> {
        let options = CsvOptions {
            null_values: vec!["NA".into(), "-".into()],
            ..CsvOptions::default()
        };
        let (types, rows, _) = read(b"a,b\n1,NA\n-,2\n", &options)?;
        assert_eq!(types[0].1, "int64");
        assert_eq!(rows, [json!([1, null]), json!([null, 2])]);
        let options = CsvOptions {
            header: Some(false),
            all_text: true,
            delimiter: Some('a'),
            ..CsvOptions::default()
        };
        assert_eq!(read(b"1a2\n", &options)?.1, [json!(["1", "2"])]);
        Ok(())
    }
}
