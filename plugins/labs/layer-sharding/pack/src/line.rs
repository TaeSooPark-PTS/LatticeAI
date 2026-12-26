//! The sealed line between two computers, through a room that sees nothing but its frames.
//!
//! Both sides know one secret. Each says hello with a random part under a key of that secret,
//! and both parts make the keys of this meeting, one for each direction. After that a frame is
//! `0xff`, its number (8 bytes) and a piece of a message under AES-256-GCM with that number as
//! the nonce, so that no frame can be repeated, changed or left out unnoticed.

use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hkdf::Hkdf;
use lattice_pack_sdk::types::{StreamId, StreamProtocol, StreamRequest};
use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use sha2::Sha256;

/// Never the start of a text, so that every frame stays binary.
const HELLO: u8 = 0xfe;
const FRAME: u8 = 0xff;
const NONCE: usize = 12;
const PART: usize = 16;
/// A room passes frames of at most 64 KiB.
const PIECE: usize = 60_000;
const MOST_MESSAGE: usize = 64 << 20;
const MOST_FRAME: u32 = 64 << 10;
const WAIT: Duration = Duration::from_millis(500);

/// Passes frames to the other side.
pub trait Wire {
    fn send(&self, frame: &[u8]) -> PackResult<()>;

    /// The next frame, or nothing when none came in time.
    fn receive(&self, wait: Duration) -> PackResult<Option<Vec<u8>>>;

    /// Whether the owner stopped the work.
    fn stopped(&self) -> bool;
}

/// A room at the nearby address of one of the computers.
pub struct Room<'a> {
    host: &'a dyn Host,
    stream: StreamId,
}

impl std::fmt::Debug for Room<'_> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_tuple("Room").field(&self.stream).finish()
    }
}

impl<'a> Room<'a> {
    pub fn enter(host: &'a dyn Host, address: String) -> PackResult<Self> {
        let request = StreamRequest {
            protocol: StreamProtocol::WebSocket,
            address,
            headers: Vec::new(),
            credential: None,
        };
        let stream = host.stream_open(&request)?;
        Ok(Self { host, stream })
    }
}

impl Wire for Room<'_> {
    fn send(&self, frame: &[u8]) -> PackResult<()> {
        self.host.stream_write(self.stream, frame)
    }

    fn receive(&self, wait: Duration) -> PackResult<Option<Vec<u8>>> {
        let wait = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
        let frame = self.host.stream_read(self.stream, MOST_FRAME, wait)?;
        Ok((!frame.is_empty()).then_some(frame))
    }

    fn stopped(&self) -> bool {
        self.host.cancelled()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Asks, and runs the first layers.
    Lead,
    /// Runs the other layers.
    Help,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Self::Lead => Self::Help,
            Self::Help => Self::Lead,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Lead => "lead",
            Self::Help => "help",
        }
    }
}

pub fn random<const N: usize>() -> PackResult<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| PackError::internal(error.to_string()))?;
    Ok(bytes)
}

fn cipher(secret: &[u8], salt: &[u8], purpose: &str, side: Side) -> PackResult<Aes256Gcm> {
    let told = |error: String| PackError::internal(error);
    let mut key = [0; 32];
    let purpose = format!("lattice layers {purpose} {}", side.name());
    Hkdf::<Sha256>::new(Some(salt), secret)
        .expand(purpose.as_bytes(), &mut key)
        .map_err(|error| told(error.to_string()))?;
    Aes256Gcm::new_from_slice(&key).map_err(|error| told(error.to_string()))
}

fn numbered(number: u64) -> Nonce<aes_gcm::aead::consts::U12> {
    let mut nonce = [0; NONCE];
    nonce[4..].copy_from_slice(&number.to_be_bytes());
    nonce.into()
}

fn ended(text: &str) -> PackError {
    PackError::new(ErrorCode::Unavailable, text)
}

/// One meeting of two computers.
pub struct Line<'a, W> {
    wire: &'a W,
    secret: &'a [u8],
    side: Side,
    theirs: [u8; PART],
    seal: Aes256Gcm,
    open: Aes256Gcm,
    sent: u64,
    seen: u64,
    pub silence: Duration,
}

impl<W> std::fmt::Debug for Line<'_, W> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Line")
            .field("side", &self.side)
            .finish_non_exhaustive()
    }
}

fn hello(secret: &[u8], side: Side, own: &[u8]) -> PackResult<Vec<u8>> {
    let nonce = random::<NONCE>()?;
    let closed = cipher(secret, &[], "hello", side)?
        .encrypt(&nonce.into(), own)
        .map_err(|error| PackError::internal(error.to_string()))?;
    Ok([&[HELLO], &nonce[..], &closed].concat())
}

/// The random part of a hello of the other side. Anything else in the room is passed over.
fn heard(secret: &[u8], side: Side, frame: &[u8]) -> PackResult<Option<[u8; PART]>> {
    let Some((nonce, closed)) = frame
        .strip_prefix(&[HELLO])
        .and_then(|rest| rest.split_first_chunk::<NONCE>())
    else {
        return Ok(None);
    };
    let opened = cipher(secret, &[], "hello", side)?.decrypt(&(*nonce).into(), closed);
    Ok(opened.ok().and_then(|part| part.try_into().ok()))
}

impl<'a, W: Wire> Line<'a, W> {
    /// Waits for the other side. `silence` is how long the other side may say nothing.
    pub fn meet(
        wire: &'a W,
        secret: &'a [u8],
        side: Side,
        limit: Duration,
        silence: Duration,
    ) -> PackResult<Self> {
        let own = random::<PART>()?;
        let until = Instant::now() + limit;
        wire.send(&hello(secret, side, &own)?)?;
        loop {
            if wire.stopped() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            if Instant::now() > until {
                return Err(PackError::new(
                    ErrorCode::TimedOut,
                    "the other computer did not come",
                ));
            }
            let Some(frame) = wire.receive(WAIT)? else {
                continue;
            };
            let Some(theirs) = heard(secret, side.other(), &frame)? else {
                continue;
            };
            // WHY: whoever came second has not seen the first hello.
            wire.send(&hello(secret, side, &own)?)?;
            let salt = match side {
                Side::Lead => [own, theirs],
                Side::Help => [theirs, own],
            };
            return Ok(Self {
                wire,
                secret,
                side,
                theirs,
                seal: cipher(secret, salt.as_flattened(), "frames", side)?,
                open: cipher(secret, salt.as_flattened(), "frames", side.other())?,
                sent: 0,
                seen: 0,
                silence,
            });
        }
    }

    pub fn send(&mut self, message: &[u8]) -> PackResult<()> {
        let mut pieces = message.chunks(PIECE).peekable();
        loop {
            let piece = pieces.next().unwrap_or_default();
            let last = pieces.peek().is_none();
            let mut text = Vec::with_capacity(piece.len() + 1);
            text.push(u8::from(last));
            text.extend_from_slice(piece);
            let number = self.sent.to_be_bytes();
            let closed = self
                .seal
                .encrypt(&numbered(self.sent), Payload::from(&text[..]))
                .map_err(|error| PackError::internal(error.to_string()))?;
            self.sent += 1;
            self.wire.send(&[&[FRAME], &number[..], &closed].concat())?;
            if last {
                return Ok(());
            }
        }
    }

    fn piece(&mut self) -> PackResult<Vec<u8>> {
        let until = Instant::now() + self.silence;
        loop {
            if self.wire.stopped() {
                return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
            }
            if Instant::now() > until {
                return Err(ended("the other computer says nothing any more"));
            }
            let Some(frame) = self.wire.receive(WAIT)? else {
                continue;
            };
            if let Some(theirs) = heard(self.secret, self.side.other(), &frame)? {
                if theirs != self.theirs {
                    return Err(ended("the other computer started again"));
                }
                continue;
            }
            let Some((number, closed)) = frame
                .strip_prefix(&[FRAME])
                .and_then(|rest| rest.split_first_chunk::<8>())
            else {
                continue;
            };
            let number = u64::from_be_bytes(*number);
            let Ok(text) = self.open.decrypt(&numbered(number), closed) else {
                continue;
            };
            if number < self.seen {
                continue;
            }
            if number > self.seen {
                return Err(ended("a part of what the other computer said was lost"));
            }
            self.seen += 1;
            return Ok(text);
        }
    }

    pub fn receive(&mut self) -> PackResult<Vec<u8>> {
        let mut message = Vec::new();
        loop {
            let piece = self.piece()?;
            let Some((last, text)) = piece.split_first() else {
                return Err(ended("the other computer sent an empty frame"));
            };
            if message.len() + text.len() > MOST_MESSAGE {
                return Err(ended("the other computer sent too much"));
            }
            message.extend_from_slice(text);
            if *last == 1 {
                return Ok(message);
            }
        }
    }
}
