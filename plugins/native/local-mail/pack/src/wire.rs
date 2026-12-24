//! A connection to a mail server through the egress process of the application, which chooses TLS
//! and signs in before it hands the connection on. The pack never sees a password.

use std::time::{Duration, Instant};

use lattice_pack_sdk::{
    ErrorCode, Host, PackError, PackResult, StreamId, StreamProtocol, StreamRequest,
};

use crate::account::Account;

const ANSWER: Duration = Duration::from_secs(60);
const LOOK_MS: u32 = 200;
const PART: u32 = 256 * 1024;
/// Longest answer that is kept in memory.
const MAX_HELD: usize = 32 * 1024 * 1024;

pub struct Wire<'a> {
    host: &'a dyn Host,
    stream: StreamId,
    held: Vec<u8>,
    at: usize,
}

impl Drop for Wire<'_> {
    fn drop(&mut self) {
        let _ = self.host.stream_close(self.stream);
    }
}

impl<'a> Wire<'a> {
    pub fn open(
        host: &'a dyn Host,
        protocol: StreamProtocol,
        address: &str,
        account: &Account,
    ) -> PackResult<Self> {
        let stream = host.stream_open(&StreamRequest {
            protocol,
            address: address.into(),
            headers: Vec::new(),
            credential: Some(account.credential.clone()),
        })?;
        Ok(Self {
            host,
            stream,
            held: Vec::new(),
            at: 0,
        })
    }

    pub fn write(&self, bytes: &[u8]) -> PackResult<()> {
        self.host.stream_write(self.stream, bytes)
    }

    fn more(&mut self, until: Instant) -> PackResult<()> {
        if self.at > 0 {
            self.held.drain(..self.at);
            self.at = 0;
        }
        if self.held.len() > MAX_HELD {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "the answer of the server is too long",
            ));
        }
        loop {
            if self.host.cancelled() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            let part = self.host.stream_read(self.stream, PART, LOOK_MS)?;
            if !part.is_empty() {
                self.held.extend_from_slice(&part);
                return Ok(());
            }
            if Instant::now() > until {
                return Err(PackError::new(
                    ErrorCode::TimedOut,
                    "the mail server does not answer",
                ));
            }
        }
    }

    /// The next line without its end.
    pub fn line(&mut self) -> PackResult<Vec<u8>> {
        let until = Instant::now() + ANSWER;
        let mut seen = 0;
        loop {
            let rest = &self.held[self.at..];
            if let Some(end) = rest[seen..].iter().position(|byte| *byte == b'\n') {
                let line = &rest[..seen + end];
                let line = line.strip_suffix(b"\r").unwrap_or(line).to_vec();
                self.at += seen + end + 1;
                return Ok(line);
            }
            seen = rest.len();
            self.more(until)?;
        }
    }

    pub fn exact(&mut self, length: usize) -> PackResult<Vec<u8>> {
        let until = Instant::now() + ANSWER;
        if length > MAX_HELD {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "a part of the answer is too long",
            ));
        }
        while self.held.len() - self.at < length {
            self.more(until)?;
        }
        let bytes = self.held[self.at..self.at + length].to_vec();
        self.at += length;
        Ok(bytes)
    }
}
