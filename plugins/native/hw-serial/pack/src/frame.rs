//! What is sent and what comes back.

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde::Deserialize;

/// Largest frame in bytes.
pub const MAX_FRAME: usize = 4_096;
/// Most bytes that one approval covers.
pub const MAX_SENT: usize = 64 * 1024;

/// What ends a line of text.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
    #[default]
    None,
    Cr,
    Lf,
    Crlf,
}

/// One frame as the owner wrote it.
#[derive(Debug, Clone, Deserialize)]
pub struct FrameInput {
    #[serde(default)]
    pub hex: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub ending: Ending,
    /// How long to wait for an answer after this frame.
    #[serde(default)]
    pub reply_ms: u64,
    /// The answer is complete when it ends with these bytes.
    #[serde(default)]
    pub reply_ends: Option<String>,
    /// The answer is complete when it has this many bytes.
    #[serde(default)]
    pub reply_bytes: Option<usize>,
}

/// One frame, ready to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub bytes: Vec<u8>,
    pub reply_ms: u64,
    pub ends: Vec<u8>,
    pub count: Option<usize>,
}

pub fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Reads pairs of hexadecimal digits. Spaces, commas and `0x` between them do not matter.
pub fn from_hex(text: &str) -> PackResult<Vec<u8>> {
    let bad = || PackError::invalid("needs pairs of hexadecimal digits such as `01 03 0a`");
    let mut bytes = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || c == ',') {
        let word = word
            .strip_prefix("0x")
            .or_else(|| word.strip_prefix("0X"))
            .unwrap_or(word);
        if !word.is_ascii() || !word.len().is_multiple_of(2) {
            return Err(bad());
        }
        for at in (0..word.len()).step_by(2) {
            let pair = &word[at..at + 2];
            if pair.starts_with('+') {
                return Err(bad());
            }
            bytes.push(u8::from_str_radix(pair, 16).map_err(|_| bad())?);
        }
    }
    Ok(bytes)
}

/// Bytes as text, when they are readable text.
pub fn readable(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let plain = text
        .chars()
        .all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t'));
    (plain && !text.is_empty()).then(|| text.to_string())
}

/// Checks and translates all frames before anything is opened.
pub fn frames(inputs: &[FrameInput]) -> PackResult<Vec<Frame>> {
    let mut frames = Vec::with_capacity(inputs.len());
    let mut total = 0;
    for (number, input) in inputs.iter().enumerate() {
        let here = |field: &str| format!("/frames/{number}{field}");
        let bytes = match (&input.hex, &input.text) {
            (Some(hex), None) => from_hex(hex).map_err(|error| error.at(here("/hex")))?,
            (None, Some(text)) => {
                let ending: &[u8] = match input.ending {
                    Ending::None => b"",
                    Ending::Cr => b"\r",
                    Ending::Lf => b"\n",
                    Ending::Crlf => b"\r\n",
                };
                [text.as_bytes(), ending].concat()
            }
            _ => return Err(PackError::invalid("needs either `hex` or `text`").at(here(""))),
        };
        if bytes.is_empty() {
            return Err(PackError::invalid("is empty").at(here("")));
        }
        total += bytes.len();
        if bytes.len() > MAX_FRAME || total > MAX_SENT {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!(
                    "a frame has at most {MAX_FRAME} bytes, and one approval covers {MAX_SENT}"
                ),
            )
            .at(here("")));
        }
        let ends = input
            .reply_ends
            .as_deref()
            .map(from_hex)
            .transpose()
            .map_err(|error| error.at(here("/reply_ends")))?
            .unwrap_or_default();
        frames.push(Frame {
            bytes,
            reply_ms: input.reply_ms,
            ends,
            count: input.reply_bytes,
        });
    }
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hexadecimal_text_is_read_strictly() -> PackResult<()> {
        assert_eq!(from_hex("01 03,0xFF\n0a0B")?, [1, 3, 255, 10, 11]);
        for text in ["1", "0g", "01 2", "가나", "+1", "0x"] {
            let read = from_hex(text);
            assert!(read.is_err() || text == "0x", "{text}");
        }
        assert_eq!(hex(&[1, 171]), "01 ab");
        Ok(())
    }

    #[test]
    fn only_text_is_shown_as_text() {
        assert_eq!(
            readable("온도 23.5\r\n".as_bytes()).as_deref(),
            Some("온도 23.5\r\n")
        );
        assert_eq!(readable(&[0x01, 0x03]), None);
        assert_eq!(readable(&[0xff]), None);
        assert_eq!(readable(b""), None);
    }
}
