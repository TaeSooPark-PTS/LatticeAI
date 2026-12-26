//! Arrow IPC, as a file or as a stream, in record batches.

use std::collections::VecDeque;
use std::sync::Arc;

use arrow::array::RecordBatch;
use arrow::buffer::Buffer;
use arrow::datatypes::SchemaRef;
use arrow::ipc::convert::try_fb_to_schema;
use arrow::ipc::reader::{read_footer_length, FileDecoder, StreamDecoder};
use arrow::ipc::{root_as_footer, Block};
use lattice_pack_sdk::{PackError, PackResult};

use crate::source::Source;
use crate::{error, fail};

const FILE_MAGIC: &[u8] = b"ARROW1";

/// Bytes at the end of an IPC file: the length of the footer and the magic.
const TRAILER: u64 = 10;

/// How much of a stream is fetched at a time.
const PART: u64 = 4 * 1024 * 1024;

/// Reads the record batches of one Arrow IPC file or stream.
pub struct IpcReader<'a> {
    source: &'a Source<'a>,
    schema: SchemaRef,
    form: Form,
}

enum Form {
    File {
        decoder: Box<FileDecoder>,
        blocks: VecDeque<Block>,
    },
    Stream(Box<Stream>),
}

struct Stream {
    decoder: StreamDecoder,
    part: Buffer,
    next: u64,
}

/// True when the bytes start like Arrow IPC.
pub fn is_ipc(head: &[u8]) -> bool {
    head.starts_with(FILE_MAGIC) || head.starts_with(&[0xff; 4])
}

impl<'a> IpcReader<'a> {
    pub fn open(source: &'a Source<'a>) -> PackResult<Self> {
        let head = source.head(8)?;
        if head.starts_with(FILE_MAGIC) {
            return Self::open_file(source);
        }
        if !is_ipc(&head) {
            return Err(PackError::invalid(format!(
                "`{}` is not Arrow IPC",
                source.name()
            )));
        }
        let mut stream = Stream {
            decoder: StreamDecoder::new(),
            part: Buffer::from(&[] as &[u8]),
            next: 0,
        };
        let schema = stream.schema(source)?;
        Ok(Self {
            source,
            schema,
            form: Form::Stream(Box::new(stream)),
        })
    }

    fn open_file(source: &'a Source<'a>) -> PackResult<Self> {
        let damaged =
            |reason: &str| PackError::invalid(format!("`{}` is damaged: {reason}", source.name()));
        let end = source
            .size()
            .checked_sub(TRAILER)
            .ok_or_else(|| damaged("it is too short"))?;
        let trailer: [u8; TRAILER as usize] = source.range(end, TRAILER)?[..]
            .try_into()
            .map_err(|_| damaged("it is too short"))?;
        let length = read_footer_length(trailer).map_err(|e| fail(source.name(), &e))? as u64;
        let start = end
            .checked_sub(length)
            .ok_or_else(|| damaged("its footer is longer than the file"))?;
        let bytes = source.range(start, length)?;
        let footer = root_as_footer(&bytes).map_err(|_| damaged("its footer is unreadable"))?;
        let schema = footer.schema().ok_or_else(|| damaged("it has no schema"))?;
        if !schema.endianness().equals_to_target_endianness() {
            return Err(PackError::unsupported(format!(
                "`{}` has another byte order",
                source.name()
            )));
        }
        let schema = Arc::new(try_fb_to_schema(schema).map_err(|e| fail(source.name(), &e))?);
        let mut decoder = FileDecoder::new(schema.clone(), footer.version());
        for block in footer.dictionaries().iter().flatten() {
            let bytes = read_block(source, block)?;
            decoder
                .read_dictionary(block, &bytes)
                .map_err(|e| fail(source.name(), &e))?;
        }
        let blocks = footer
            .recordBatches()
            .iter()
            .flatten()
            .copied()
            .collect::<VecDeque<_>>();
        Ok(Self {
            source,
            schema,
            form: Form::File {
                decoder: Box::new(decoder),
                blocks,
            },
        })
    }

    pub fn schema(&self) -> SchemaRef {
        self.schema.clone()
    }

    /// The next record batch, or nothing at the end.
    pub fn read(&mut self) -> PackResult<Option<RecordBatch>> {
        if self.source.host().cancelled() {
            return Err(error::stopped());
        }
        match &mut self.form {
            Form::File { decoder, blocks } => {
                while let Some(block) = blocks.pop_front() {
                    let bytes = read_block(self.source, &block)?;
                    let batch = decoder
                        .read_record_batch(&block, &bytes)
                        .map_err(|e| fail(self.source.name(), &e))?;
                    if batch.is_some() {
                        return Ok(batch);
                    }
                }
                Ok(None)
            }
            Form::Stream(stream) => stream.read(self.source),
        }
    }
}

impl Iterator for IpcReader<'_> {
    type Item = PackResult<RecordBatch>;

    fn next(&mut self) -> Option<Self::Item> {
        self.read().transpose()
    }
}

fn read_block(source: &Source<'_>, block: &Block) -> PackResult<Buffer> {
    let part = |value: i64| {
        u64::try_from(value).map_err(|_| {
            PackError::invalid(format!("`{}` is damaged: a negative size", source.name()))
        })
    };
    let length = part(block.metaDataLength().into())?.saturating_add(part(block.bodyLength())?);
    if length < 8 {
        return Err(PackError::invalid(format!(
            "`{}` is damaged: an empty block",
            source.name()
        )));
    }
    source
        .range(part(block.offset())?, length)
        .map(Buffer::from)
}

impl Stream {
    fn fill(&mut self, source: &Source<'_>) -> PackResult<bool> {
        if self.part.is_empty() {
            let left = source.size() - self.next;
            let length = if source.is_mapped() {
                left
            } else {
                left.min(PART)
            };
            self.part = source.range(self.next, length)?.into();
            self.next += length;
        }
        Ok(!self.part.is_empty())
    }

    /// Feeds the decoder one message at a time until it knows the schema.
    fn schema(&mut self, source: &Source<'_>) -> PackResult<SchemaRef> {
        while self.fill(source)? {
            let step = self.part.len().min(64);
            let mut piece = self.part.slice_with_length(0, step);
            self.decoder
                .decode(&mut piece)
                .map_err(|e| fail(source.name(), &e))?;
            self.part.advance(step - piece.len());
            if let Some(schema) = self.decoder.schema() {
                return Ok(schema);
            }
        }
        Err(PackError::invalid(format!(
            "`{}` ended before its schema",
            source.name()
        )))
    }

    fn read(&mut self, source: &Source<'_>) -> PackResult<Option<RecordBatch>> {
        while self.fill(source)? {
            let batch = self
                .decoder
                .decode(&mut self.part)
                .map_err(|e| fail(source.name(), &e))?;
            if batch.is_some() {
                return Ok(batch);
            }
        }
        self.decoder.finish().map_err(|e| fail(source.name(), &e))?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use arrow::array::{DictionaryArray, Int64Array, StringArray};
    use arrow::datatypes::Int32Type;
    use arrow::error::ArrowError;
    use arrow::ipc::writer::{FileWriter, StreamWriter};
    use serde_json::json;

    use super::*;
    use crate::source::tests::host;

    fn batches() -> Result<Vec<RecordBatch>, ArrowError> {
        (0..3_i64)
            .map(|n| {
                let words: DictionaryArray<Int32Type> =
                    vec!["가", "나", "가"].into_iter().collect();
                RecordBatch::try_from_iter([
                    ("n", Arc::new(Int64Array::from(vec![n, n + 1, n + 2])) as _),
                    (
                        "s",
                        Arc::new(StringArray::from(vec![Some("a"), None, Some("c")])) as _,
                    ),
                    ("d", Arc::new(words) as _),
                ])
            })
            .collect()
    }

    fn encode(batches: &[RecordBatch], file: bool) -> Result<Vec<u8>, ArrowError> {
        let mut bytes = Vec::new();
        let schema = batches[0].schema();
        if file {
            let mut writer = FileWriter::try_new(&mut bytes, &schema)?;
            batches.iter().try_for_each(|batch| writer.write(batch))?;
            writer.finish()?;
        } else {
            let mut writer = StreamWriter::try_new(&mut bytes, &schema)?;
            batches.iter().try_for_each(|batch| writer.write(batch))?;
            writer.finish()?;
        }
        Ok(bytes)
    }

    fn read(bytes: &[u8]) -> PackResult<Vec<RecordBatch>> {
        let host = host(&[("a.arrow", bytes)])?;
        let request = host.request("sum", json!({}));
        let source = Source::open(&host, &request.blobs[0])?;
        let reader = IpcReader::open(&source)?;
        reader.collect()
    }

    #[test]
    fn reads_files_and_streams() -> Result<(), Box<dyn std::error::Error>> {
        let batches = batches()?;
        for file in [true, false] {
            assert_eq!(read(&encode(&batches, file)?)?, batches);
        }
        Ok(())
    }

    #[test]
    fn refuses_damaged_input_without_a_panic() -> Result<(), Box<dyn std::error::Error>> {
        assert!(read(b"id,name\n1,a\n").is_err());
        assert!(read(b"").is_err());
        assert!(read(b"ARROW1").is_err());
        for file in [true, false] {
            let whole = encode(&batches()?, file)?;
            for cut in (1..whole.len() - 16).step_by(7) {
                let got = read(&whole[..cut]);
                let fewer = !file && got.as_ref().is_ok_and(|got| got.len() < 3);
                assert!(got.is_err() || fewer, "{cut} bytes were accepted");
            }
        }
        Ok(())
    }
}
