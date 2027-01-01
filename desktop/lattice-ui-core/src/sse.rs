//! Reads server-sent events from pieces of any size.

use serde_json::Value;

/// What one frame may hold at most, as in the command line client of the host.
const MOST_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// The number a stream can be continued after.
    pub id: Option<String>,
    pub event: String,
    pub data: String,
}

impl Frame {
    /// The data as JSON, or null when it is something else.
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.data).unwrap_or_default()
    }
}

/// A frame grew beyond every limit.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLong;

/// Keeps what did not end yet. Lines that only keep the connection alive leave nothing behind.
#[derive(Debug, Default)]
pub struct Reader {
    line: Vec<u8>,
    id: Option<String>,
    event: Option<String>,
    data: Option<String>,
}

impl Reader {
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<Frame>, TooLong> {
        let mut frames = Vec::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(part);
            if self.line.len() + self.data.as_ref().map_or(0, String::len) > MOST_BYTES {
                return Err(TooLong);
            }
            if part.ends_with(b"\n") {
                let line = std::mem::take(&mut self.line);
                let line = String::from_utf8_lossy(&line);
                frames.extend(self.take(line.trim_end_matches(['\n', '\r'])));
            }
        }
        Ok(frames)
    }

    fn take(&mut self, line: &str) -> Option<Frame> {
        if line.is_empty() {
            let event = self.event.take();
            return self.data.take().map(|data| Frame {
                id: self.id.clone(),
                event: event.unwrap_or_else(|| "message".to_owned()),
                data,
            });
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "id" => self.id = Some(value.to_owned()),
            "event" => self.event = Some(value.to_owned()),
            "data" => match &mut self.data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => self.data = Some(value.to_owned()),
            },
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAM: &str = ": keepalive\n\nid: 7\nevent: agent_step\ndata: {\"a\":1}\n\n\
        data: {\"chunk\":\"안녕\"}\r\n\r\ndata: one\ndata: two\n\n: keepalive\n\ndata: [DONE]\n\ndata: cut";

    #[test]
    fn pieces_of_every_size_give_the_same_frames() {
        let whole = Reader::default().push(STREAM.as_bytes()).unwrap();
        let data: Vec<&str> = whole.iter().map(|frame| frame.data.as_str()).collect();
        assert_eq!(
            data,
            [r#"{"a":1}"#, r#"{"chunk":"안녕"}"#, "one\ntwo", "[DONE]"]
        );
        assert_eq!(whole[0].event, "agent_step");
        assert_eq!(whole[0].id.as_deref(), Some("7"));
        assert_eq!(whole[1].event, "message");
        assert_eq!(whole[1].json()["chunk"], "안녕");
        for size in 1..STREAM.len() {
            let mut reader = Reader::default();
            let pieces = STREAM.as_bytes().chunks(size);
            let frames: Vec<Frame> = pieces
                .flat_map(|piece| reader.push(piece).unwrap())
                .collect();
            assert_eq!(frames, whole, "{size}");
        }
    }

    #[test]
    fn a_frame_without_an_end_does_not_fill_the_memory() {
        let mut reader = Reader::default();
        let piece = vec![b'a'; MOST_BYTES];
        assert!(reader.push(&piece).is_ok());
        assert_eq!(reader.push(b"a"), Err(TooLong));
    }
}
