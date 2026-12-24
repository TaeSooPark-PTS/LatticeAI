//! The part of HTTP/1.1 that exporters of telemetry speak.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flate2::read::MultiGzDecoder;

const HEAD: usize = 32 * 1024;
/// The largest body, also after it is unpacked.
pub const BODY: usize = 64 * 1024 * 1024;
/// A request has to be complete after this time.
const PATIENCE: Duration = Duration::from_secs(30);
/// How often a waiting connection looks whether it is over.
const TICK: Duration = Duration::from_millis(100);

/// What a program sent.
pub struct Message {
    pub method: String,
    pub path: String,
    pub json: bool,
    pub body: Vec<u8>,
    pub close: bool,
}

/// Why a request is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub why: &'static str,
}

pub enum Failure {
    /// Say this and close.
    Refused(Refusal),
    /// Nobody is there any more, or the time is over.
    Gone,
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Gone
    }
}

fn refused<T>(status: u16, why: &'static str) -> Result<T, Failure> {
    Err(Failure::Refused(Refusal { status, why }))
}

/// The memory that all connections share.
pub struct Room {
    left: AtomicUsize,
}

impl Room {
    pub fn new(bytes: usize) -> Self {
        Self {
            left: AtomicUsize::new(bytes),
        }
    }

    fn take(&self, bytes: usize) -> bool {
        self.left
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                left.checked_sub(bytes)
            })
            .is_ok()
    }
}

/// A share of the room, which goes back when it is dropped.
pub struct Share<'r> {
    room: &'r Room,
    bytes: usize,
}

impl<'r> Share<'r> {
    pub fn new(room: &'r Room) -> Self {
        Self { room, bytes: 0 }
    }

    /// Makes sure that there is a place for so many bytes.
    fn grow(&mut self, wanted: usize) -> Result<(), Failure> {
        if wanted <= self.bytes {
            return Ok(());
        }
        let step = (wanted - self.bytes).next_multiple_of(64 * 1024);
        if !self.room.take(step) {
            return refused(503, "too much is coming in at once");
        }
        self.bytes += step;
        Ok(())
    }
}

impl Drop for Share<'_> {
    fn drop(&mut self) {
        self.room.left.fetch_add(self.bytes, Ordering::AcqRel);
    }
}

/// One program that is connected.
pub struct Connection<'s> {
    stream: TcpStream,
    /// Bytes that came in and are not used yet.
    bytes: Vec<u8>,
    ended: &'s AtomicBool,
}

struct Head {
    size: usize,
    message: Message,
    gzip: bool,
    chunked: bool,
    length: usize,
    waits: bool,
}

impl<'s> Connection<'s> {
    pub fn new(stream: TcpStream, ended: &'s AtomicBool) -> io::Result<Self> {
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(TICK))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            bytes: Vec::new(),
            ended,
        })
    }

    /// Waits for more bytes. `until` is nothing between two requests.
    fn more(&mut self, until: Option<Instant>) -> Result<(), Failure> {
        let mut buffer = [0; 16 * 1024];
        loop {
            match self.stream.read(&mut buffer) {
                Ok(0) => return Err(Failure::Gone),
                Ok(got) => {
                    self.bytes.extend_from_slice(&buffer[..got]);
                    return Ok(());
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(Failure::Gone),
            }
            if self.ended.load(Ordering::Relaxed) {
                return Err(Failure::Gone);
            }
            if until.is_some_and(|until| Instant::now() > until) {
                return refused(408, "the request did not arrive in time");
            }
        }
    }

    /// The next request, unpacked.
    pub fn next(&mut self, share: &mut Share<'_>) -> Result<Message, Failure> {
        if self.bytes.is_empty() {
            self.more(None)?;
        }
        let until = Some(Instant::now() + PATIENCE);
        let head = loop {
            if let Some(head) = head(&self.bytes)? {
                break head;
            }
            if self.bytes.len() > HEAD {
                return refused(431, "the head of the request is too long");
            }
            self.more(until)?;
        };
        self.bytes.drain(..head.size);
        if head.waits {
            self.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        }
        let mut message = head.message;
        if head.chunked {
            self.chunks(&mut message.body, share, until)?;
        } else {
            if head.length > BODY {
                return refused(413, "the message is larger than 64 MiB");
            }
            share.grow(head.length)?;
            while self.bytes.len() < head.length {
                self.more(until)?;
            }
            message.body = self.bytes.drain(..head.length).collect();
        }
        if head.gzip {
            message.body = unpacked(&message.body, share)?;
        }
        Ok(message)
    }

    fn chunks(
        &mut self,
        body: &mut Vec<u8>,
        share: &mut Share<'_>,
        until: Option<Instant>,
    ) -> Result<(), Failure> {
        loop {
            let (start, size) = loop {
                match httparse::parse_chunk_size(&self.bytes) {
                    Ok(httparse::Status::Complete(found)) => break found,
                    Ok(httparse::Status::Partial) if self.bytes.len() < HEAD => self.more(until)?,
                    _ => return refused(400, "a chunk has no size"),
                }
            };
            self.bytes.drain(..start);
            if size == 0 {
                return self.trailer(until);
            }
            let size = usize::try_from(size).unwrap_or(usize::MAX);
            if size > BODY - body.len() {
                return refused(413, "the message is larger than 64 MiB");
            }
            share.grow(body.len() + size)?;
            while self.bytes.len() < size + 2 {
                self.more(until)?;
            }
            if self.bytes[size..size + 2] != *b"\r\n" {
                return refused(400, "a chunk has a wrong size");
            }
            body.extend_from_slice(&self.bytes[..size]);
            self.bytes.drain(..size + 2);
        }
    }

    /// Reads the lines after the last chunk, up to an empty one.
    fn trailer(&mut self, until: Option<Instant>) -> Result<(), Failure> {
        loop {
            while let Some(end) = self.bytes.windows(2).position(|two| two == b"\r\n") {
                self.bytes.drain(..end + 2);
                if end == 0 {
                    return Ok(());
                }
            }
            if self.bytes.len() > HEAD {
                return refused(431, "the end of the request is too long");
            }
            self.more(until)?;
        }
    }

    pub fn answer(&mut self, status: u16, json: bool, body: &[u8], close: bool) -> io::Result<()> {
        let reason = match status {
            200 => "OK",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            408 => "Request Timeout",
            413 => "Content Too Large",
            415 => "Unsupported Media Type",
            431 => "Request Header Fields Too Large",
            _ => "Service Unavailable",
        };
        let form = if json {
            "application/json"
        } else {
            "application/x-protobuf"
        };
        let more = match (status, close) {
            (503, _) => "Retry-After: 1\r\nConnection: close\r\n",
            (405, _) => "Allow: POST\r\nConnection: close\r\n",
            (_, true) => "Connection: close\r\n",
            _ => "",
        };
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: {form}\r\nContent-Length: {}\r\n{more}\r\n",
            body.len()
        );
        self.stream.write_all(&[head.as_bytes(), body].concat())
    }

    /// Lets the other side read the answer before the connection goes away.
    pub fn close(mut self) {
        if self.stream.shutdown(std::net::Shutdown::Write).is_err() {
            return;
        }
        let until = Instant::now() + Duration::from_millis(500);
        let mut buffer = [0; 16 * 1024];
        while Instant::now() < until {
            if !matches!(self.stream.read(&mut buffer), Ok(got) if got > 0) {
                return;
            }
        }
    }
}

fn head(bytes: &[u8]) -> Result<Option<Head>, Failure> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut request = httparse::Request::new(&mut headers);
    let size = match request.parse(bytes) {
        Ok(httparse::Status::Complete(size)) => size,
        Ok(httparse::Status::Partial) => return Ok(None),
        Err(_) => return refused(400, "this is not HTTP"),
    };
    let mut head = Head {
        size,
        message: Message {
            method: request.method.unwrap_or_default().to_string(),
            path: request.path.unwrap_or_default().to_string(),
            json: false,
            body: Vec::new(),
            close: request.version == Some(0),
        },
        gzip: false,
        chunked: false,
        length: 0,
        waits: false,
    };
    let (mut hosts, mut lengths) = (0, 0);
    let mut known = false;
    for header in request.headers.iter() {
        let Ok(value) = std::str::from_utf8(header.value) else {
            return refused(400, "a header is not text");
        };
        let value = value.trim();
        let is = |name: &str| header.name.eq_ignore_ascii_case(name);
        if is("host") {
            hosts += 1;
            if !is_here(value) {
                return refused(403, "only programs on this computer may send");
            }
        } else if is("origin") {
            // WHY: a web page of a stranger can send to this computer, and says so with this header.
            return refused(403, "web pages may not send");
        } else if is("content-length") {
            lengths += 1;
            head.length = match value.parse() {
                Ok(length) if value.bytes().all(|byte| byte.is_ascii_digit()) => length,
                _ => return refused(400, "the length is not a number"),
            };
        } else if is("transfer-encoding") {
            if !value.eq_ignore_ascii_case("chunked") {
                return refused(400, "this transfer encoding is not known");
            }
            head.chunked = true;
        } else if is("content-encoding") {
            match value.to_ascii_lowercase().as_str() {
                "gzip" | "x-gzip" => head.gzip = true,
                "" | "identity" => {}
                _ => return refused(415, "only gzip can be unpacked"),
            }
        } else if is("content-type") {
            let form = value.split(';').next().unwrap_or_default().trim();
            head.message.json = form.eq_ignore_ascii_case("application/json");
            known = head.message.json || form.eq_ignore_ascii_case("application/x-protobuf");
        } else if is("connection") {
            head.message.close |= value.to_ascii_lowercase().contains("close");
        } else if is("expect") {
            head.waits = value.eq_ignore_ascii_case("100-continue");
        }
    }
    if hosts > 1 || lengths > 1 || (head.chunked && lengths > 0) {
        return refused(400, "a header is there twice");
    }
    if head.message.method == "POST" && !known {
        return refused(415, "send application/x-protobuf or application/json");
    }
    Ok(Some(head))
}

/// True for a name of this computer, with or without a port.
fn is_here(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => name,
        _ => host,
    };
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "[::1]"
}

fn unpacked(packed: &[u8], share: &mut Share<'_>) -> Result<Vec<u8>, Failure> {
    let mut all = Vec::new();
    let mut from = MultiGzDecoder::new(packed);
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => return Ok(all),
            Ok(got) => {
                if all.len() + got > BODY {
                    return refused(413, "the message is larger than 64 MiB when it is unpacked");
                }
                share.grow(packed.len() + all.len() + got)?;
                all.extend_from_slice(&buffer[..got]);
            }
            Err(_) => return refused(400, "the message cannot be unpacked"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(request: &str) -> u16 {
        match head(request.as_bytes()) {
            Ok(Some(_)) => 200,
            Err(Failure::Refused(refusal)) => refusal.status,
            _ => 0,
        }
    }

    #[test]
    fn only_this_computer_may_send() {
        let post = |more: &str| {
            status(&format!(
                "POST /v1/logs HTTP/1.1\r\nContent-Type: application/json\r\n{more}\r\n"
            ))
        };
        for host in [
            "localhost:4318",
            "127.0.0.1:4318",
            "[::1]:4318",
            "LOCALHOST",
            "[::1]",
        ] {
            assert_eq!(post(&format!("Host: {host}\r\n")), 200, "{host}");
        }
        for host in [
            "evil.example:4318",
            "127.0.0.1.evil.example",
            "localhost.evil.example:1",
            "0.0.0.0",
            "",
        ] {
            assert_eq!(post(&format!("Host: {host}\r\n")), 403, "{host}");
        }
        assert_eq!(
            post("Host: localhost\r\nOrigin: https://evil.example\r\n"),
            403
        );
        assert_eq!(post("Host: localhost\r\nOrigin: null\r\n"), 403);
    }

    #[test]
    fn unclear_requests_are_refused() {
        let post = |more: &str| {
            status(&format!(
                "POST /v1/logs HTTP/1.1\r\nHost: localhost\r\n{more}\r\n"
            ))
        };
        let json = "Content-Type: application/json\r\n";
        assert_eq!(post(""), 415);
        assert_eq!(post("Content-Type: text/plain\r\n"), 415);
        assert_eq!(
            post(&format!("{json}Content-Length: 1\r\nContent-Length: 2\r\n")),
            400
        );
        assert_eq!(
            post(&format!(
                "{json}Content-Length: 1\r\nTransfer-Encoding: chunked\r\n"
            )),
            400
        );
        assert_eq!(post(&format!("{json}Content-Length: +1\r\n")), 400);
        assert_eq!(post(&format!("{json}Content-Encoding: br\r\n")), 415);
        assert_eq!(status("\0\0\0"), 400);
        assert_eq!(status("POST / HTTP/1.1\r\nHost: loc"), 0);
    }
}
