use std::time::Duration;

use bytes::Bytes;
use reqwest::Response;
use serde_json::Value;

use super::{Provider, TransportError, RESPONSE_LIMIT};

pub struct LlmStream {
    response: Response,
    provider: Provider,
    idle: Duration,
    input: Bytes,
    line: Vec<u8>,
    data: Vec<u8>,
    eof: bool,
    done: bool,
}

impl LlmStream {
    /// Reads an OpenAI-compatible response with the same checks as the native transport.
    pub fn openai(response: Response, idle: Duration) -> Self {
        Self::new(response, Provider::OpenAi, idle)
    }

    pub(super) fn new(response: Response, provider: Provider, idle: Duration) -> Self {
        Self {
            response,
            provider,
            idle,
            input: Bytes::new(),
            line: Vec::new(),
            data: Vec::new(),
            eof: false,
            done: false,
        }
    }

    pub async fn next_text(&mut self) -> Result<Option<String>, TransportError> {
        while !self.done {
            if let Some(frame) = self.frame().await? {
                if frame == b"[DONE]" {
                    self.done = true;
                    return Ok(None);
                }
                let value: Value =
                    serde_json::from_slice(&frame).map_err(|_| TransportError::InvalidResponse)?;
                if value["type"] == "message_stop" && self.provider == Provider::Anthropic {
                    self.done = true;
                    return Ok(None);
                }
                let piece = text(self.provider, &value, true)?;
                if self.provider == Provider::OpenAi {
                    self.done = value["choices"][0]["finish_reason"]
                        .as_str()
                        .is_some_and(|reason| !reason.trim().is_empty());
                }
                if !piece.is_empty() {
                    return Ok(Some(piece));
                }
            } else {
                self.done = true;
                if self.provider == Provider::OpenAi {
                    return Err(TransportError::InvalidResponse);
                }
            }
        }
        Ok(None)
    }

    async fn frame(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        loop {
            if let Some(newline) = self.input.iter().position(|&item| item == b'\n') {
                if self.line.len() + newline > RESPONSE_LIMIT {
                    return Err(TransportError::Limit);
                }
                let line = self.input.split_to(newline + 1);
                self.line.extend_from_slice(&line[..newline]);
                if self.consume_line()? {
                    return Ok(Some(std::mem::take(&mut self.data)));
                }
                continue;
            }
            if self.line.len() + self.input.len() > RESPONSE_LIMIT {
                return Err(TransportError::Limit);
            }
            self.line.extend_from_slice(&self.input);
            self.input = Bytes::new();
            if self.eof {
                if !self.line.is_empty() {
                    self.consume_line()?;
                }
                return Ok((!self.data.is_empty()).then(|| std::mem::take(&mut self.data)));
            }
            match tokio::time::timeout(self.idle, self.response.chunk()).await {
                Ok(Ok(Some(input))) => self.input = input,
                Ok(Ok(None)) => self.eof = true,
                Ok(Err(_)) => return Err(TransportError::Connection),
                Err(_) => return Err(TransportError::IdleTimeout),
            }
        }
    }

    fn consume_line(&mut self) -> Result<bool, TransportError> {
        let line = self.line.strip_suffix(b"\r").unwrap_or(&self.line);
        let dispatch = line.is_empty() && !self.data.is_empty();
        if let Some(data) = line.strip_prefix(b"data:") {
            let data = data.strip_prefix(b" ").unwrap_or(data);
            if self.data.len() + data.len() + 1 > RESPONSE_LIMIT {
                return Err(TransportError::Limit);
            }
            if !self.data.is_empty() {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(data);
        }
        self.line.clear();
        Ok(dispatch)
    }
}

pub(super) fn text(
    provider: Provider,
    value: &Value,
    streaming: bool,
) -> Result<String, TransportError> {
    if value.get("error").is_some() || value["type"] == "error" {
        return Err(TransportError::Provider);
    }
    let result = match provider {
        Provider::OpenAi => value["choices"][0][if streaming { "delta" } else { "message" }]
            ["content"]
            .as_str()
            .map(str::to_string),
        Provider::Anthropic if streaming => value["delta"]["text"]
            .as_str()
            .or_else(|| value["content_block"]["text"].as_str())
            .map(str::to_string),
        Provider::Anthropic => parts(&value["content"]),
        Provider::Gemini => parts(&value["candidates"][0]["content"]["parts"]),
    };
    match result {
        Some(piece) => Ok(piece),
        None if streaming => Ok(String::new()),
        None => Err(TransportError::InvalidResponse),
    }
}

fn parts(value: &Value) -> Option<String> {
    let parts = value.as_array()?;
    Some(
        parts
            .iter()
            .filter(|part| part["thought"] != true)
            .filter_map(|part| part["text"].as_str())
            .collect(),
    )
}
