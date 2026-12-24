//! Speaks the Debug Adapter Protocol with an adapter.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde_json::{json, Value};

/// Largest message that is read. Adapters answer in pages, so real ones stay far below.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
/// Most events that wait to be looked at. Programs that print without end make many.
const MAX_WAITING: usize = 100_000;

pub struct Event {
    pub name: String,
    pub body: Value,
}

pub struct Client {
    writer: Box<dyn Write + Send>,
    inbox: Receiver<Value>,
    events: VecDeque<Event>,
    answers: BTreeMap<u64, Value>,
    sequence: u64,
    pub patience: Duration,
}

fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = Vec::new();
        if reader
            .by_ref()
            .take(8192)
            .read_until(b'\n', &mut line)
            .ok()?
            == 0
        {
            return None;
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if line.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length.filter(|length| *length <= MAX_MESSAGE)?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body)
        .or_else(|_| serde_json::from_str(&String::from_utf8_lossy(&body)))
        .ok()
}

impl Client {
    pub fn new(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
    ) -> PackResult<Self> {
        let (sender, inbox) = channel();
        std::thread::Builder::new()
            .name("dap-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(reader);
                while let Some(message) = read_message(&mut reader) {
                    if sender.send(message).is_err() {
                        return;
                    }
                }
            })
            .map_err(|error| PackError::internal(error.to_string()))?;
        Ok(Self {
            writer: Box::new(writer),
            inbox,
            events: VecDeque::new(),
            answers: BTreeMap::new(),
            sequence: 0,
            patience: Duration::from_secs(20),
        })
    }

    fn write(&mut self, mut message: Value) -> PackResult<u64> {
        self.sequence += 1;
        message["seq"] = json!(self.sequence);
        let body = message.to_string();
        let head = format!("Content-Length: {}\r\n\r\n", body.len());
        self.writer
            .write_all(head.as_bytes())
            .and_then(|()| self.writer.write_all(body.as_bytes()))
            .and_then(|()| self.writer.flush())
            .map_err(|_| gone())?;
        Ok(self.sequence)
    }

    /// Sends a request without waiting for its answer.
    pub fn send(&mut self, command: &str, arguments: &Value) -> PackResult<u64> {
        self.write(json!({"type": "request", "command": command, "arguments": arguments}))
    }

    /// Sends a request and waits for its answer. Events that arrive meanwhile are kept.
    pub fn request(&mut self, command: &str, arguments: &Value) -> PackResult<Value> {
        let sequence = self.send(command, arguments)?;
        self.answer(sequence, command)
    }

    /// Waits for the answer to a request that was sent before.
    pub fn answer(&mut self, sequence: u64, command: &str) -> PackResult<Value> {
        let deadline = Instant::now() + self.patience;
        loop {
            let Some(message) = self.answers.remove(&sequence) else {
                if self.next(deadline)? {
                    continue;
                }
                return Err(PackError::new(
                    ErrorCode::TimedOut,
                    format!("the debugger did not answer `{command}`"),
                ));
            };
            return check(&message, command);
        }
    }

    /// The answer to a request, if it has come already.
    pub fn early_answer(&mut self, sequence: u64, command: &str) -> Option<PackResult<Value>> {
        self.answers
            .remove(&sequence)
            .map(|message| check(&message, command))
    }

    /// Takes one message in and puts it where it belongs. False when none came by the deadline.
    fn next(&mut self, deadline: Instant) -> PackResult<bool> {
        let left = deadline.saturating_duration_since(Instant::now());
        let message = match self.inbox.recv_timeout(left) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => return Ok(false),
            Err(RecvTimeoutError::Disconnected) => return Err(gone()),
        };
        match message["type"].as_str() {
            Some("response") => {
                if let Some(sequence) = message["request_seq"].as_u64() {
                    self.answers.insert(sequence, message);
                }
            }
            Some("event") if self.events.len() < MAX_WAITING => self.events.push_back(Event {
                name: message["event"].as_str().unwrap_or_default().to_owned(),
                body: message["body"].clone(),
            }),
            Some("request") => {
                self.write(json!({
                    "type": "response",
                    "request_seq": message["seq"],
                    "command": message["command"],
                    "success": false,
                    "message": "not allowed",
                }))?;
            }
            _ => {}
        }
        Ok(true)
    }

    /// Next event, or nothing at the deadline.
    pub fn event(&mut self, deadline: Instant) -> PackResult<Option<Event>> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(Some(event));
            }
            if !self.next(deadline)? {
                return Ok(None);
            }
        }
    }
}

fn check(message: &Value, command: &str) -> PackResult<Value> {
    if message["success"] == json!(true) {
        return Ok(message["body"].clone());
    }
    let reason = message
        .pointer("/body/error/format")
        .or(message.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("no reason given");
    Err(PackError::new(
        ErrorCode::Unavailable,
        format!("the debugger refused `{command}`: {reason}"),
    ))
}

fn gone() -> PackError {
    PackError::new(ErrorCode::Unavailable, "the debugger ended unexpectedly")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(value: &Value) -> Vec<u8> {
        let body = value.to_string();
        format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn answers_and_events_are_told_apart() -> PackResult<()> {
        let mut bytes = b"Some-Header: x\r\n".to_vec();
        bytes.extend(frame(
            &json!({"type": "event", "event": "output", "body": {"output": "한글"}}),
        ));
        bytes.extend(frame(
            &json!({"type": "request", "seq": 3, "command": "runInTerminal"}),
        ));
        bytes.extend(frame(
            &json!({"type": "response", "request_seq": 1, "success": true, "body": {"a": 1}}),
        ));
        let mut client = Client::new(std::io::Cursor::new(bytes), Vec::new())?;
        assert_eq!(client.request("initialize", &json!({}))?, json!({"a": 1}));
        let event = client.event(Instant::now())?;
        assert!(event.is_some_and(|event| event.body["output"] == json!("한글")));
        assert!(client.request("threads", &json!({})).is_err());
        Ok(())
    }

    #[test]
    fn a_message_that_is_too_long_ends_the_talk() {
        let mut long = std::io::Cursor::new(b"Content-Length: 99999999999\r\n\r\n".to_vec());
        assert!(read_message(&mut long).is_none());
    }
}
