//! Files of JSON objects: one per line, or all of them in one array.

use std::fmt::{self, Formatter};
use std::io::{self, BufRead, Read};
use std::sync::Arc;

use arrow::array::RecordBatch;
use arrow::datatypes::{DataType, Field, Fields, Schema, SchemaRef};
use arrow::json::reader::{Decoder, ReaderBuilder};
use encoding_rs::Encoding;
use lattice_pack_sdk::{PackError, PackResult};
use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use crate::convert::{convert, OnError};
use crate::error::{fail, stopped};
use crate::source::Source;
use crate::text::{encoding, Findings, Utf8Reader};

const BATCH: usize = 8_192;
const WHOLE: u64 = 256 * 1024 * 1024;
const LEADING: u64 = 1_000_000;
/// Most columns that the objects may have together.
const MOST_COLUMNS: usize = 5_000;

/// A JSON file whose schema is known.
pub struct JsonFile<'a> {
    source: &'a Source<'a>,
    pub encoding: &'static Encoding,
    pub looked_at: u64,
    pub whole: bool,
    schema: SchemaRef,
    /// Some column holds values of several kinds, which are kept as JSON text.
    mixed: bool,
}

/// True when text starts like JSON objects.
pub fn is_json(head: &str) -> bool {
    let mut parts = head.trim_start().chars().filter(|c| !c.is_whitespace());
    matches!(
        (parts.next(), parts.next()),
        (Some('{'), Some('"' | '}') | None) | (Some('['), Some('{' | ']'))
    )
}

impl<'a> JsonFile<'a> {
    pub fn open(source: &'a Source<'a>, named: Option<&str>) -> PackResult<Self> {
        let encoding = encoding(source, named)?;
        let mut kind = Kind::Object(Vec::new());
        let mut rows = 0;
        let text = Objects::new(Utf8Reader::new(source, encoding)?);
        let mut objects = serde_json::Deserializer::from_reader(text).into_iter::<Kind>();
        let whole = loop {
            let Some(object) = objects.next() else {
                break true;
            };
            let object = object.map_err(|error| unreadable(source, rows, error))?;
            if !matches!(object, Kind::Object(_)) {
                return Err(PackError::invalid(format!(
                    "`{}`: value {} is not an object",
                    source.name(),
                    rows + 1
                )));
            }
            kind = kind.join(object);
            rows += 1;
            if rows % 1_024 == 0 && source.host().cancelled() {
                return Err(stopped());
            }
            if source.size() > WHOLE && rows >= LEADING {
                break false;
            }
        };
        let Kind::Object(fields) = kind else {
            return Err(PackError::internal("objects joined into something else"));
        };
        if fields.len() > MOST_COLUMNS {
            return Err(PackError::unsupported(format!(
                "`{}` has more than {MOST_COLUMNS} different keys",
                source.name()
            )));
        }
        let mixed = fields.iter().any(|(_, kind)| kind.is_mixed());
        let fields: Vec<Field> = fields
            .into_iter()
            .map(|(name, kind)| Field::new(name, kind.data_type(), true))
            .collect();
        Ok(Self {
            source,
            encoding,
            looked_at: rows,
            whole,
            schema: Arc::new(Schema::new(fields)),
            mixed,
        })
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
    ) -> PackResult<JsonRows<'a>> {
        let broken = |error| fail(self.source.name(), &error);
        let own = Arc::new(self.schema.project(columns).map_err(broken)?);
        let decoder = ReaderBuilder::new(own.clone())
            .with_batch_size(BATCH)
            .with_coerce_primitive(true)
            .build_decoder()
            .map_err(broken)?;
        let text = Utf8Reader::new(self.source, self.encoding)?;
        let findings = text.findings();
        Ok(JsonRows {
            source: self.source,
            text: Objects::new(text),
            decoder,
            own,
            schema: Arc::new(schema.project(columns).map_err(broken)?),
            mixed: self.mixed,
            on_error,
            read: 0,
            lost: 0,
            findings,
        })
    }
}

fn unreadable(source: &Source<'_>, rows: u64, error: serde_json::Error) -> PackError {
    if error.is_io() {
        fail(source.name(), &io::Error::from(error))
    } else {
        PackError::invalid(format!("`{}` after {rows} objects: {error}", source.name()))
    }
}

/// The rows of a JSON file.
pub struct JsonRows<'a> {
    source: &'a Source<'a>,
    text: Objects<Utf8Reader<'a>>,
    decoder: Decoder,
    /// The schema in which the values are decoded, before they are converted.
    own: SchemaRef,
    schema: SchemaRef,
    mixed: bool,
    on_error: OnError,
    read: u64,
    pub lost: u64,
    findings: Findings,
}

impl JsonRows<'_> {
    pub fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    pub fn is_broken(&self) -> bool {
        self.findings.is_broken()
    }

    pub fn read(&mut self) -> PackResult<Option<RecordBatch>> {
        if self.source.host().cancelled() {
            return Err(stopped());
        }
        let batch = if self.mixed {
            self.by_value()?
        } else {
            self.by_text()?
        };
        let Some(batch) = batch else {
            return Ok(None);
        };
        let mut columns = Vec::with_capacity(batch.num_columns());
        for (column, field) in batch.columns().iter().zip(self.schema.fields()) {
            let first = self.read + 1;
            let (made, lost) = convert(
                column,
                field.data_type(),
                field.name(),
                first,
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
            .map_err(|error| fail(self.source.name(), &error))
    }

    fn by_text(&mut self) -> PackResult<Option<RecordBatch>> {
        let name = self.source.name();
        loop {
            let part = self.text.fill_buf().map_err(|error| fail(name, &error))?;
            if part.is_empty() {
                break;
            }
            let length = part.len();
            let used = self
                .decoder
                .decode(part)
                .map_err(|error| fail(name, &error))?;
            self.text.consume(used);
            if used < length {
                break;
            }
        }
        self.decoder.flush().map_err(|error| fail(name, &error))
    }

    /// Slower: values of a column with several kinds are turned into texts first.
    fn by_value(&mut self) -> PackResult<Option<RecordBatch>> {
        let mut rows = Vec::with_capacity(BATCH);
        let read = self.read;
        let source = self.source;
        let mut values = serde_json::Deserializer::from_reader(&mut self.text).into_iter();
        while rows.len() < BATCH {
            let Some(object) = values.next() else {
                break;
            };
            let object: Map<String, Value> =
                object.map_err(|error| unreadable(source, read + rows.len() as u64, error))?;
            rows.push(plain(object, self.own.fields()));
        }
        if rows.is_empty() {
            return Ok(None);
        }
        self.decoder
            .serialize(&rows)
            .map_err(|error| fail(source.name(), &error))?;
        self.decoder
            .flush()
            .map_err(|error| fail(source.name(), &error))
    }
}

/// The object with a text wherever the schema has one and the object has something else.
fn plain(object: Map<String, Value>, fields: &Fields) -> Value {
    object
        .into_iter()
        .filter_map(|(name, value)| {
            let (_, field) = fields.find(&name)?;
            let value = match (value, field.data_type()) {
                (Value::Null, _) => Value::Null,
                (value @ (Value::Array(_) | Value::Object(_)), DataType::Utf8) => {
                    value.to_string().into()
                }
                (value, _) => value,
            };
            Some((name, value))
        })
        .collect::<Map<_, _>>()
        .into()
}

/// What the values of a column have in common.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Nothing,
    Truth,
    Whole,
    Number,
    Text,
    List(Box<Kind>),
    Object(Vec<(String, Kind)>),
    /// Lists or objects together with something else.
    Mixed,
}

impl Kind {
    fn is_mixed(&self) -> bool {
        match self {
            Self::Mixed => true,
            Self::List(inner) => inner.is_mixed(),
            Self::Object(fields) => fields.iter().any(|(_, kind)| kind.is_mixed()),
            _ => false,
        }
    }

    fn join(self, other: Self) -> Self {
        match (self, other) {
            (a, b) if a == b => a,
            (Self::Nothing, kind) | (kind, Self::Nothing) => kind,
            (Self::Whole, Self::Number) | (Self::Number, Self::Whole) => Self::Number,
            (Self::List(a), Self::List(b)) => Self::List(Box::new(a.join(*b))),
            (Self::Object(mut fields), Self::Object(more)) => {
                for (name, kind) in more {
                    match fields.iter_mut().find(|(known, _)| *known == name) {
                        Some((_, known)) => {
                            let before = std::mem::replace(known, Self::Nothing);
                            *known = before.join(kind);
                        }
                        None => fields.push((name, kind)),
                    }
                }
                Self::Object(fields)
            }
            (Self::List(_) | Self::Object(_) | Self::Mixed, _)
            | (_, Self::List(_) | Self::Object(_) | Self::Mixed) => Self::Mixed,
            _ => Self::Text,
        }
    }

    fn data_type(self) -> DataType {
        if self.is_mixed() {
            return DataType::Utf8;
        }
        match self {
            Self::Truth => DataType::Boolean,
            Self::Whole => DataType::Int64,
            Self::Number => DataType::Float64,
            Self::Nothing | Self::Text | Self::Mixed => DataType::Utf8,
            Self::List(inner) => DataType::new_list(inner.data_type(), true),
            // WHY: Parquet cannot hold a group without fields.
            Self::Object(fields) if fields.is_empty() => DataType::Utf8,
            Self::Object(fields) => DataType::Struct(
                fields
                    .into_iter()
                    .map(|(name, kind)| Field::new(name, kind.data_type(), true))
                    .collect(),
            ),
        }
    }
}

/// Reads only the kinds of the values, with the keys of an object in the order of the file.
impl<'de> Deserialize<'de> for Kind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(KindVisitor)
    }
}

struct KindVisitor;

impl<'de> Visitor<'de> for KindVisitor {
    type Value = Kind;

    fn expecting(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Kind, E> {
        Ok(Kind::Nothing)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Kind, E> {
        Ok(Kind::Truth)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Kind, E> {
        Ok(Kind::Whole)
    }

    fn visit_u64<E>(self, number: u64) -> Result<Kind, E> {
        Ok(if i64::try_from(number).is_ok() {
            Kind::Whole
        } else {
            Kind::Number
        })
    }

    fn visit_f64<E>(self, _: f64) -> Result<Kind, E> {
        Ok(Kind::Number)
    }

    fn visit_str<E>(self, _: &str) -> Result<Kind, E> {
        Ok(Kind::Text)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Kind, A::Error> {
        let mut inner = Kind::Nothing;
        while let Some(kind) = items.next_element::<Kind>()? {
            inner = inner.join(kind);
        }
        // WHY: only the values of a column are turned into texts, not those within them.
        Ok(if inner.is_mixed() {
            Kind::Mixed
        } else {
            Kind::List(Box::new(inner))
        })
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Kind, A::Error> {
        let mut fields: Vec<(String, Kind)> = Vec::new();
        while let Some((name, kind)) = entries.next_entry::<String, Kind>()? {
            match fields.iter_mut().find(|(known, _)| *known == name) {
                Some((_, known)) => *known = kind,
                None => fields.push((name, kind)),
            }
        }
        Ok(Kind::Object(fields))
    }
}

/// Objects one after the other, also when the file is one array of them: the brackets and commas
/// of an outer array become spaces.
struct Objects<R> {
    text: R,
    part: Vec<u8>,
    start: usize,
    depth: usize,
    in_text: bool,
    escaped: bool,
    /// Whether the file is an array, once its first character is known.
    array: Option<bool>,
}

impl<R: BufRead> Objects<R> {
    fn new(text: R) -> Self {
        Self {
            text,
            part: Vec::new(),
            start: 0,
            depth: 0,
            in_text: false,
            escaped: false,
            array: None,
        }
    }

    fn blank(&mut self) {
        for byte in &mut self.part {
            if self.in_text {
                match *byte {
                    _ if self.escaped => self.escaped = false,
                    b'\\' => self.escaped = true,
                    b'"' => self.in_text = false,
                    _ => {}
                }
                continue;
            }
            match *byte {
                b'"' => self.in_text = true,
                b'[' if self.depth == 0 && self.array.is_none() => {
                    self.array = Some(true);
                    *byte = b' ';
                }
                b']' if self.depth == 0 && self.array == Some(true) => *byte = b' ',
                b',' if self.depth == 0 && self.array == Some(true) => *byte = b' ',
                b'[' | b'{' => {
                    self.array.get_or_insert(false);
                    self.depth += 1;
                }
                b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                _ => {}
            }
        }
    }
}

impl<R: BufRead> BufRead for Objects<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        const PART: usize = 256 * 1024;
        if self.start == self.part.len() {
            let text = self.text.fill_buf()?;
            let length = text.len().min(PART);
            self.part.clear();
            self.part.extend_from_slice(&text[..length]);
            self.start = 0;
            self.text.consume(length);
            if self.array != Some(false) {
                self.blank();
            }
        }
        Ok(&self.part[self.start..])
    }

    fn consume(&mut self, amount: usize) {
        self.start = (self.start + amount).min(self.part.len());
    }
}

impl<R: BufRead> Read for Objects<R> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let part = self.fill_buf()?;
        let length = part.len().min(into.len());
        into[..length].copy_from_slice(&part[..length]);
        self.consume(length);
        Ok(length)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::source::tests::host;
    use crate::value::{row, type_name};

    fn read(text: &str) -> PackResult<(Vec<String>, Vec<Value>)> {
        let host = host(&[("a.jsonl", text.as_bytes())])?;
        let request = host.request("sum", json!({}));
        let source = Source::open(&host, &request.blobs[0])?;
        let file = JsonFile::open(&source, None)?;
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
            .map(|field| format!("{}: {}", field.name(), type_name(field.data_type())))
            .collect();
        Ok((types, values))
    }

    #[test]
    fn reads_lines_and_arrays() -> PackResult<()> {
        let lines = "{\"a\":1,\"b\":[1,2],\"c\":{\"d\":\"],[\\\"\"}}\n\n{\"a\":2.5,\"e\":true}\n";
        let array = "[ {\"a\":1,\"b\":[1,2],\"c\":{\"d\":\"],[\\\"\"}},\n {\"a\":2.5,\"e\":true} ]";
        for text in [lines, array] {
            let (types, rows) = read(text)?;
            assert_eq!(
                types,
                [
                    "a: float64",
                    "b: list<int64>",
                    "c: struct<d: string>",
                    "e: bool"
                ]
            );
            assert_eq!(
                rows,
                [
                    json!([1.0, [1, 2], {"d": "],[\""}, null]),
                    json!([2.5, null, null, true])
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn keeps_values_of_several_kinds_as_text() -> PackResult<()> {
        let text = "{\"p\":{\"x\":1},\"n\":1}\n{\"p\":\"plain\",\"n\":\"two\"}\n{\"p\":[1,{\"y\":2}],\"n\":null}\n";
        let (types, rows) = read(text)?;
        assert_eq!(types, ["p: string", "n: string"]);
        assert_eq!(
            rows,
            [
                json!(["{\"x\":1}", "1"]),
                json!(["plain", "two"]),
                json!(["[1,{\"y\":2}]", null])
            ]
        );
        Ok(())
    }

    #[test]
    fn reads_more_than_one_batch() -> PackResult<()> {
        use std::fmt::Write;
        for mixed in [false, true] {
            let mut text = String::from("[");
            for n in 0..20_000 {
                let odd = if mixed && n == 9_000 { "[1]" } else { "\"x\"" };
                write!(
                    text,
                    "{}{{\"n\":{n},\"s\":{odd}}}",
                    if n == 0 { "" } else { "," }
                )
                .map_err(|error| PackError::internal(error.to_string()))?;
            }
            text.push(']');
            let (_, rows) = read(&text)?;
            assert_eq!(rows.len(), 20_000);
            assert_eq!(rows[9_000], json!([9_000, if mixed { "[1]" } else { "x" }]));
            assert_eq!(rows[19_999], json!([19_999, "x"]));
        }
        Ok(())
    }

    #[test]
    fn says_where_a_file_breaks() {
        let message = |text: &str| {
            read(text)
                .err()
                .map(|error| error.message)
                .unwrap_or_default()
        };
        assert!(message("{\"a\":1}\n{\"a\":").contains("after 1 objects"));
        assert!(message("1\n").contains("not an object"));
    }
}
