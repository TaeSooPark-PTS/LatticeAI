//! Text files in the encodings that people have, read as UTF-8.

use std::cell::Cell;
use std::io::{self, BufRead, Read};
use std::rc::Rc;

use encoding_rs::{CoderResult, Decoder, Encoding, EUC_KR, SHIFT_JIS, UTF_16BE, UTF_16LE, UTF_8};
use lattice_pack_sdk::{PackError, PackResult};

use crate::source::{Source, SourceReader};

/// How much is looked at to tell an encoding.
const SAMPLE: u64 = 256 * 1024;
const PART: usize = 256 * 1024;

/// The encoding that a caller named, or that the start of the file suggests.
pub fn encoding(source: &Source<'_>, named: Option<&str>) -> PackResult<&'static Encoding> {
    if let Some(name) = named {
        let label = match name.to_ascii_lowercase().as_str() {
            "cp949" | "ms949" | "uhc" => "euc-kr".into(),
            other => other.to_string(),
        };
        return Encoding::for_label(label.as_bytes()).ok_or_else(|| {
            PackError::invalid(format!("`{name}` is not a known text encoding")).at("/encoding")
        });
    }
    let sample = source.head(SAMPLE)?;
    if let Some((encoding, _)) = Encoding::for_bom(&sample) {
        return Ok(encoding);
    }
    if std::str::from_utf8(&sample).map_or_else(|e| e.error_len().is_none(), |_| true) {
        return Ok(match zeros(&sample) {
            Some(encoding) => encoding,
            None => UTF_8,
        });
    }
    if let Some(encoding) = zeros(&sample) {
        return Ok(encoding);
    }
    let fits = |encoding: &'static Encoding| {
        // WHY: the sample may end within a character, so its last bytes prove nothing.
        let whole = &sample[..sample.len().saturating_sub(1)];
        encoding
            .decode_without_bom_handling_and_without_replacement(whole)
            .or_else(|| encoding.decode_without_bom_handling_and_without_replacement(&sample))
            .is_some()
    };
    [EUC_KR, SHIFT_JIS]
        .into_iter()
        .find(|encoding| fits(encoding))
        .map_or(Ok(encoding_rs::WINDOWS_1252), Ok)
}

/// UTF-16 without a mark: every second byte of plain text is zero.
fn zeros(sample: &[u8]) -> Option<&'static Encoding> {
    let count = |start: usize| {
        sample
            .iter()
            .skip(start)
            .step_by(2)
            .filter(|b| **b == 0)
            .count()
    };
    let (even, odd) = (count(0), count(1));
    let many = sample.len() / 5;
    if odd > many && even <= odd / 10 {
        Some(UTF_16LE)
    } else if even > many && odd <= even / 10 {
        Some(UTF_16BE)
    } else {
        None
    }
}

/// What a reader found while it converted a file.
#[derive(Debug, Clone, Default)]
pub struct Findings {
    /// A place that is not valid in the encoding.
    broken: Rc<Cell<bool>>,
}

impl Findings {
    pub fn is_broken(&self) -> bool {
        self.broken.get()
    }
}

/// A file as UTF-8, without its byte order mark.
pub struct Utf8Reader<'a> {
    bytes: SourceReader<'a>,
    decoder: Decoder,
    /// UTF-8 is handed on as it is once its mark is gone.
    plain: bool,
    text: Vec<u8>,
    start: usize,
    end: usize,
    ended: bool,
    findings: Findings,
}

impl<'a> Utf8Reader<'a> {
    pub fn new(source: &'a Source<'a>, encoding: &'static Encoding) -> PackResult<Self> {
        let plain = encoding == UTF_8;
        let mark = plain && source.head(3)?[..] == *b"\xef\xbb\xbf";
        Ok(Self {
            bytes: source.reader(if mark { 3 } else { 0 }),
            decoder: encoding.new_decoder_with_bom_removal(),
            plain,
            text: if plain { Vec::new() } else { vec![0; PART] },
            start: 0,
            end: 0,
            ended: false,
            findings: Findings::default(),
        })
    }

    pub fn findings(&self) -> Findings {
        self.findings.clone()
    }
}

impl BufRead for Utf8Reader<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.plain {
            return self.bytes.fill_buf();
        }
        while self.start == self.end && !self.ended {
            let input = self.bytes.fill_buf()?;
            let last = input.is_empty();
            let (result, read, written, broken) =
                self.decoder.decode_to_utf8(input, &mut self.text, last);
            self.bytes.consume(read);
            (self.start, self.end) = (0, written);
            self.ended = last && result == CoderResult::InputEmpty;
            if broken {
                self.findings.broken.set(true);
            }
        }
        Ok(&self.text[self.start..self.end])
    }

    fn consume(&mut self, amount: usize) {
        if self.plain {
            self.bytes.consume(amount);
        } else {
            self.start = (self.start + amount).min(self.end);
        }
    }
}

impl Read for Utf8Reader<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let part = self.fill_buf()?;
        let length = part.len().min(into.len());
        into[..length].copy_from_slice(&part[..length]);
        self.consume(length);
        Ok(length)
    }
}

/// Up to `most` bytes from the start of the text, cut at the end of a line if there is one.
pub fn sample(source: &Source<'_>, encoding: &'static Encoding, most: u64) -> PackResult<String> {
    let mut bytes = Vec::new();
    Utf8Reader::new(source, encoding)?
        .take(most)
        .read_to_end(&mut bytes)
        .map_err(|error| crate::fail(source.name(), &error))?;
    let whole = bytes.len() < most as usize;
    let end = match bytes.iter().rposition(|byte| *byte == b'\n') {
        Some(end) if !whole => end + 1,
        _ => bytes.len(),
    };
    Ok(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::source::tests::host;

    fn read(bytes: &[u8], named: Option<&str>) -> PackResult<(String, &'static str, bool)> {
        let host = host(&[("a.txt", bytes)])?;
        let request = host.request("sum", json!({}));
        let source = Source::open(&host, &request.blobs[0])?;
        let encoding = encoding(&source, named)?;
        let mut reader = Utf8Reader::new(&source, encoding)?;
        let mut text = String::new();
        reader
            .read_to_string(&mut text)
            .map_err(|error| crate::fail("a", &error))?;
        Ok((text, encoding.name(), reader.findings().is_broken()))
    }

    #[test]
    fn reads_the_encodings_of_korean_files() -> PackResult<()> {
        let text = "이름,금액\n김하늘,1200\n뷁,3\n".repeat(20_000);
        let utf_16 = |unit: fn(u16) -> [u8; 2], mark: &[u8]| -> Vec<u8> {
            let units = text.encode_utf16().flat_map(unit);
            mark.iter().copied().chain(units).collect()
        };
        let mut marked = b"\xef\xbb\xbf".to_vec();
        marked.extend_from_slice(text.as_bytes());
        for (bytes, name) in [
            (text.as_bytes().to_vec(), "UTF-8"),
            (marked, "UTF-8"),
            (EUC_KR.encode(&text).0.into_owned(), "EUC-KR"),
            (utf_16(u16::to_le_bytes, b"\xff\xfe"), "UTF-16LE"),
            (utf_16(u16::to_be_bytes, b"\xfe\xff"), "UTF-16BE"),
        ] {
            let (got, encoding, broken) = read(&bytes, None)?;
            assert_eq!(encoding, name);
            assert!(got == text && !broken, "{name}");
        }
        let latin: Vec<u8> = "id,name\n1,x\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(read(&latin, None)?.1, "UTF-16LE");
        Ok(())
    }

    #[test]
    fn a_named_encoding_wins_and_damage_is_noticed() -> PackResult<()> {
        assert_eq!(read(b"\xb0\xa1", Some("CP949"))?.0, "가");
        assert!(read(b"a\xff\xffb", Some("cp949"))?.2);
        assert!(read(b"a", Some("klingon")).is_err());
        Ok(())
    }
}
