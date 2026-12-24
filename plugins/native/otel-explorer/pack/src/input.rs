//! Reads the files of a request, whatever form they have, and hides secrets before anyone else
//! sees what is in them.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read};
use std::rc::Rc;

use encoding_rs::{Decoder, Encoding, EUC_KR, UTF_16BE, UTF_16LE, UTF_8};
use flate2::read::MultiGzDecoder;
use lattice_pack_sdk::{
    Blob, BlobId, ErrorCode, Host, PackError, PackResult, Request, MAX_BLOB_READ,
};
use serde::de::IgnoredAny;
use serde::Serialize;
use serde_json::Value;

use crate::binary::{self, Signal};
use crate::clock::Clock;
use crate::json;
use crate::lines::Joiner;
use crate::mask::{Mask, Masked};
use crate::model::{Item, Origin};
use crate::record;

const CHUNK: usize = 64 * 1024;
/// A longer line, document or message is not read.
const LONGEST: usize = 64 * 1024 * 1024;
/// A single OTLP message that is a whole file.
const WHOLE: usize = 128 * 1024 * 1024;

/// Where something stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Place {
    pub file: u32,
    /// Counted from 1; 0 when the file has no lines.
    pub line: u64,
}

/// What was read from a file.
#[derive(Debug, Clone, Serialize)]
pub struct Source {
    pub file: String,
    pub format: &'static str,
    pub spans: u64,
    pub logs: u64,
    pub metrics: u64,
    /// Lines or messages that are damaged.
    pub unreadable: u64,
    /// The file ends in the middle of its compressed data.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut_off: bool,
}

/// Takes what is in the files, one by one, without secrets.
pub type Visit<'a> = dyn FnMut(Place, &Origin, Item) -> PackResult<()> + 'a;

struct BlobReader<'a> {
    host: &'a dyn Host,
    id: BlobId,
    at: u64,
}

impl Read for BlobReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let want = out.len().min(MAX_BLOB_READ as usize) as u32;
        let bytes = self
            .host
            .blob_read(self.id, self.at, want)
            .map_err(|error| io::Error::other(error.to_string()))?;
        out[..bytes.len()].copy_from_slice(&bytes);
        self.at += bytes.len() as u64;
        Ok(bytes.len())
    }
}

/// Counts what goes through, to know how far the reading is.
struct Counted<R> {
    inner: R,
    count: Rc<Cell<u64>>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let got = self.inner.read(out)?;
        self.count.set(self.count.get() + got as u64);
        Ok(got)
    }
}

pub struct Reader<'a> {
    host: &'a dyn Host,
    files: &'a [Blob],
    pub clock: Clock,
    pub mask: Mask,
    pub sources: Vec<Source>,
    known: Option<(Origin, Origin)>,
    rounds: u64,
    round: u64,
}

impl<'a> Reader<'a> {
    pub fn new(host: &'a dyn Host, request: &'a Request) -> PackResult<Self> {
        if request.blobs.is_empty() {
            return Err(PackError::invalid("a file is needed").at("/files"));
        }
        Ok(Self {
            host,
            files: &request.blobs,
            clock: Clock {
                now_ms: request.now_ms,
                offset_minutes: request.utc_offset_minutes,
            },
            mask: Mask::new()?,
            sources: Vec::new(),
            known: None,
            rounds: 1,
            round: 0,
        })
    }

    /// Says how often the files are going to be read, for the progress.
    pub fn rounds(mut self, rounds: u64) -> Self {
        self.rounds = rounds;
        self
    }

    pub fn masked(&self) -> Vec<Masked> {
        self.mask.found()
    }

    /// Reads all files from their start. What was counted before is counted anew.
    pub fn read(&mut self, visit: &mut Visit<'_>) -> PackResult<()> {
        self.sources.clear();
        self.mask.forget();
        self.known = None;
        let files = self.files;
        let total: u64 = files.iter().map(|file| file.size).sum::<u64>().max(1);
        let mut before = 0;
        for (index, blob) in files.iter().enumerate() {
            let count = Rc::new(Cell::new(0));
            let raw: Box<dyn Read> = match &blob.path {
                Some(path) => Box::new(File::open(path).map_err(|error| lost(blob, &error))?),
                None => Box::new(BlobReader {
                    host: self.host,
                    id: blob.id,
                    at: 0,
                }),
            };
            let raw = Counted {
                inner: raw,
                count: count.clone(),
            };
            let share = 1_000.0 / (total * self.rounds) as f64;
            let start = before + self.round * total;
            let mut one = One {
                reader: self,
                blob,
                index: index as u32,
                source: Source {
                    file: blob.name.clone(),
                    format: "empty",
                    spans: 0,
                    logs: 0,
                    metrics: 0,
                    unreadable: 0,
                    cut_off: false,
                },
                visit,
                far: &|| ((start + count.get()) as f64 * share) as u32,
            };
            one.read(raw)?;
            let source = one.source;
            self.sources.push(source);
            before += blob.size;
        }
        self.round += 1;
        Ok(())
    }

    fn stop_when_cancelled(&self) -> PackResult<()> {
        if self.host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "cancelled"));
        }
        Ok(())
    }

    fn give(
        &mut self,
        place: Place,
        origin: &Origin,
        mut item: Item,
        visit: &mut Visit<'_>,
    ) -> PackResult<()> {
        self.mask.item(&mut item);
        if !matches!(&self.known, Some((raw, _)) if raw == origin) {
            let mut clean = origin.clone();
            self.mask.origin(&mut clean);
            self.known = Some((origin.clone(), clean));
        }
        match &self.known {
            Some((_, clean)) => visit(place, clean, item),
            None => Ok(()),
        }
    }
}

fn lost(blob: &Blob, error: &io::Error) -> PackError {
    PackError::new(
        ErrorCode::NotFound,
        format!("cannot read `{}`: {error}", blob.name),
    )
}

/// Reads one file.
struct One<'r, 'a, 'v> {
    reader: &'r mut Reader<'a>,
    blob: &'r Blob,
    index: u32,
    source: Source,
    visit: &'r mut Visit<'v>,
    far: &'r dyn Fn() -> u32,
}

impl One<'_, '_, '_> {
    fn read(&mut self, mut raw: impl Read) -> PackResult<()> {
        let mut head = Vec::new();
        self.more(&mut raw, &mut head, 2)?;
        if head.starts_with(&[0x1F, 0x8B]) {
            let all = io::Cursor::new(head).chain(raw);
            return self.plain(MultiGzDecoder::new(io::BufReader::with_capacity(
                CHUNK, all,
            )));
        }
        if head.starts_with(&[0x28, 0xB5]) {
            return Err(self.not_known("Zstandard files have to be unpacked first"));
        }
        self.plain(io::Cursor::new(head).chain(raw))
    }

    fn not_known(&self, why: &str) -> PackError {
        PackError::unsupported(format!("`{}`: {why}", self.blob.name))
    }

    /// Reads until there are so many bytes, or no more.
    fn more(
        &mut self,
        raw: &mut impl Read,
        bytes: &mut Vec<u8>,
        wanted: usize,
    ) -> PackResult<bool> {
        let mut buffer = vec![0; CHUNK];
        while bytes.len() < wanted {
            let got = match raw.read(&mut buffer) {
                Ok(got) => got,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::InvalidInput
                            | io::ErrorKind::InvalidData
                    ) =>
                {
                    self.source.cut_off = true;
                    0
                }
                Err(error) => return Err(lost(self.blob, &error)),
            };
            if got == 0 {
                return Ok(false);
            }
            bytes.extend_from_slice(&buffer[..got]);
        }
        Ok(true)
    }

    fn plain(&mut self, mut raw: impl Read) -> PackResult<()> {
        let mut head = Vec::new();
        self.more(&mut raw, &mut head, CHUNK)?;
        if head.is_empty() {
            return Ok(());
        }
        let encoding = match encoding(&head) {
            Some(encoding) => encoding,
            None => return self.messages(raw, head),
        };
        let mut text = Text {
            decoder: encoding.new_decoder(),
            bytes: head,
            text: String::new(),
            at: 0,
            ended: false,
        };
        text.decode(false);
        let start = text.text.trim_start();
        let first = start.lines().next().unwrap_or_default();
        let ends = start.len() > first.len();
        let document = start.starts_with(['{', '['])
            && ends
            && start[1..]
                .trim_start()
                .starts_with(['"', '{', '}', ']', '['])
            && serde_json::from_str::<IgnoredAny>(first).is_err();
        if document || start.starts_with("[{") {
            let mut fits = true;
            while !text.ended && fits {
                self.pull(&mut raw, &mut text)?;
                fits = text.text.len() <= LONGEST;
            }
            if fits && self.document(text.text.trim())? {
                return Ok(());
            }
        }
        self.lines(raw, text)
    }

    /// Reads and decodes the next part.
    fn pull(&mut self, raw: &mut impl Read, text: &mut Text) -> PackResult<()> {
        self.reader.stop_when_cancelled()?;
        text.bytes.clear();
        let goes_on = self.more(raw, &mut text.bytes, CHUNK)?;
        text.decode(!goes_on);
        self.reader.host.progress((self.far)().min(990), "reading");
        Ok(())
    }

    fn give(&mut self, line: u64, origin: &Origin, item: Item) -> PackResult<()> {
        match &item {
            Item::Span(_) => self.source.spans += 1,
            Item::Log(_) => self.source.logs += 1,
            Item::Metric(_) => self.source.metrics += 1,
        }
        let place = Place {
            file: self.index,
            line,
        };
        self.reader.give(place, origin, item, self.visit)
    }

    /// A file that is one JSON document, or several with line breaks inside. False when it is not.
    fn document(&mut self, text: &str) -> PackResult<bool> {
        let documents: Vec<usize> = {
            let mut stream = serde_json::Deserializer::from_str(text).into_iter::<IgnoredAny>();
            let mut ends = Vec::new();
            loop {
                match stream.next() {
                    None => break,
                    Some(Ok(_)) => ends.push(stream.byte_offset()),
                    Some(Err(_)) => return Ok(false),
                }
            }
            ends
        };
        let mut start = 0;
        for end in documents {
            let one = &text[start..end];
            start = end;
            if json::looks_like(one) {
                self.source.format = "otlp_json";
                if json::read(one, &mut |origin, item| self.give(0, origin, item))?.is_ok() {
                    continue;
                }
                self.source.unreadable += 1;
                continue;
            }
            if self.source.format == "empty" {
                self.source.format = "json";
            }
            let records = match serde_json::from_str(one) {
                Ok(Value::Array(records)) => records,
                Ok(record) => vec![record],
                Err(_) => Vec::new(),
            };
            for value in records {
                let inner = value.to_string();
                if json::looks_like(&inner) {
                    self.source.format = "otlp_json";
                    if json::read(&inner, &mut |origin, item| self.give(0, origin, item))?.is_err()
                    {
                        self.source.unreadable += 1;
                    }
                    continue;
                }
                let record = record::from_json(value, self.reader.clock);
                let origin = record.origin();
                self.give(0, &origin, Item::Log(record.log))?;
            }
        }
        Ok(true)
    }

    fn lines(&mut self, mut raw: impl Read, mut text: Text) -> PackResult<()> {
        self.source.format = "text";
        let mut joiner = Joiner::new(self.reader.clock);
        let mut number = 0;
        let mut too_long = false;
        loop {
            while let Some(end) = text.text[text.at..].find('\n') {
                let start = text.at;
                text.at += end + 1;
                number += 1;
                if std::mem::take(&mut too_long) {
                    continue;
                }
                self.line(&text.text[start..start + end], number, &mut joiner)?;
            }
            text.text.drain(..text.at);
            text.at = 0;
            if text.ended {
                break;
            }
            if text.text.len() > LONGEST {
                text.text.clear();
                self.source.unreadable += u64::from(!too_long);
                too_long = true;
            }
            self.pull(&mut raw, &mut text)?;
        }
        if !text.text.is_empty() && !too_long {
            self.line(&text.text, number + 1, &mut joiner)?;
        }
        joiner.finish(&mut |line, record| {
            let origin = record.origin();
            self.give(line, &origin, Item::Log(record.log))
        })?;
        self.source.unreadable += joiner.damaged;
        Ok(())
    }

    fn line(&mut self, line: &str, number: u64, joiner: &mut Joiner) -> PackResult<()> {
        let json = line.trim_start().starts_with('{');
        if json && json::looks_like(line) {
            joiner.finish(&mut |line, record| {
                let origin = record.origin();
                self.give(line, &origin, Item::Log(record.log))
            })?;
            let line = line.trim();
            if json::read(line, &mut |origin, item| self.give(number, origin, item))?.is_ok() {
                self.source.format = "otlp_json";
            } else {
                self.source.unreadable += 1;
            }
            return Ok(());
        }
        if json && self.source.format == "text" {
            self.source.format = "json_lines";
        }
        joiner.push(line, number, &mut |line, record| {
            let origin = record.origin();
            self.give(line, &origin, Item::Log(record.log))
        })
    }

    /// OTLP as protobuf: one message, or many with their length in front.
    fn messages(&mut self, mut raw: impl Read, mut bytes: Vec<u8>) -> PackResult<()> {
        let length = |bytes: &[u8]| {
            let four: [u8; 4] = bytes.get(..4)?.try_into().ok()?;
            Some(u32::from_be_bytes(four) as usize)
        };
        let framed = length(&bytes).is_some_and(|length| length <= LONGEST)
            && bytes.first() == Some(&0)
            && bytes.get(4) == Some(&0x0A);
        if !framed {
            if self.more(&mut raw, &mut bytes, WHOLE)? {
                return Err(PackError::new(
                    ErrorCode::LimitExceeded,
                    format!("`{}` is one message of more than 128 MiB", self.blob.name),
                ));
            }
            let signal = binary::signal(&bytes)
                .ok_or_else(|| self.not_known("this is neither text nor OpenTelemetry data"))?;
            self.source.format = "otlp_protobuf";
            return self.message(&bytes, signal);
        }
        self.source.format = "otlp_protobuf";
        while let Some(length) = length(&bytes) {
            self.reader.stop_when_cancelled()?;
            if length > LONGEST {
                self.source.unreadable += 1;
                return Ok(());
            }
            self.more(&mut raw, &mut bytes, length + 8)?;
            let Some(message) = bytes.get(4..4 + length) else {
                self.source.unreadable += 1;
                return Ok(());
            };
            if let Some(signal) = binary::signal(message) {
                self.message(message, signal)?;
            } else if length > 0 {
                self.source.unreadable += 1;
            }
            bytes.drain(..4 + length);
            self.reader.host.progress((self.far)().min(990), "reading");
        }
        self.source.unreadable += u64::from(!bytes.is_empty());
        Ok(())
    }

    fn message(&mut self, message: &[u8], signal: Signal) -> PackResult<()> {
        let name = self.blob.name.clone();
        let read = binary::read(message, signal, &name, &mut |origin, item| {
            self.give(0, origin, item)
        });
        match read {
            Err(error) if error.code == ErrorCode::InvalidInput => {
                self.source.unreadable += 1;
                Ok(())
            }
            other => other,
        }
    }
}

struct Text {
    decoder: Decoder,
    bytes: Vec<u8>,
    text: String,
    at: usize,
    ended: bool,
}

impl Text {
    fn decode(&mut self, last: bool) {
        let room = self
            .decoder
            .max_utf8_buffer_length(self.bytes.len())
            .unwrap_or(self.bytes.len() * 3 + 16);
        self.text.reserve(room);
        let (_, _, _) = self
            .decoder
            .decode_to_string(&self.bytes, &mut self.text, last);
        self.ended = last;
    }
}

/// How a text is written. Nothing for a file that is not a text.
fn encoding(head: &[u8]) -> Option<&'static Encoding> {
    if let Some((encoding, _)) = Encoding::for_bom(head) {
        return Some(encoding);
    }
    let zeros = |odd: usize| {
        head.iter()
            .skip(odd)
            .step_by(2)
            .take(512)
            .filter(|byte| **byte == 0)
            .count()
    };
    let (even, odd) = (zeros(0), zeros(1));
    let half = (head.len() / 2).min(512);
    if half >= 4 && odd * 10 > half * 7 && even == 0 {
        return Some(UTF_16LE);
    }
    if half >= 4 && even * 10 > half * 7 && odd == 0 {
        return Some(UTF_16BE);
    }
    let control = |byte: &u8| *byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r' | 0x0C | 0x1B);
    let controls = head.iter().filter(|byte| control(byte)).count();
    // WHY: a log may hold a stray control letter, a protobuf message is full of them.
    if controls * 200 > head.len() || (controls > 0 && head[0] == 0x0A) || head.contains(&0) {
        return None;
    }
    match std::str::from_utf8(head) {
        Ok(_) => Some(UTF_8),
        Err(error) if error.error_len().is_none() => Some(UTF_8),
        Err(error) => {
            let (_, _, wrong) = EUC_KR.decode(&head[..head.len() - head.len() % 2]);
            let korean = !wrong || error.valid_up_to() * 2 < head.len();
            Some(if korean && !mostly_utf8(head) {
                EUC_KR
            } else {
                UTF_8
            })
        }
    }
}

/// True when only few letters of a text are damaged.
fn mostly_utf8(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes);
    let foreign = text.chars().filter(|letter| !letter.is_ascii()).count();
    let wrong = text.chars().filter(|letter| *letter == '\u{FFFD}').count();
    wrong * 10 < foreign
}
