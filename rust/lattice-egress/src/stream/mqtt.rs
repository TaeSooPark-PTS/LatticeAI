//! Adds the sign-in to the packet that opens an MQTT session.

use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::sign_in::SignIn;
use super::Duplex;

const CONNECT: u8 = 0x10;
const SIGNED: u8 = 0b1100_0000;
const LONGEST: usize = 64 * 1024;

/// A connection that holds the first packet back until it can be completed.
pub(super) struct Joining<S> {
    stream: S,
    sign_in: Option<SignIn>,
    held: Vec<u8>,
    sent: usize,
}

impl<S: Duplex> Joining<S> {
    pub(super) fn new(stream: S, sign_in: SignIn) -> Self {
        Self {
            stream,
            sign_in: Some(sign_in),
            held: Vec::new(),
            sent: 0,
        }
    }

    fn drain(&mut self, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        while self.sent < self.held.len() {
            let wrote =
                ready!(Pin::new(&mut self.stream).poll_write(context, &self.held[self.sent..]))?;
            if wrote == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.sent += wrote;
        }
        self.held = Vec::new();
        self.sent = 0;
        Poll::Ready(Ok(()))
    }
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "the first packet does not open a session without a sign-in",
    )
}

/// The length that a packet announces and where its content starts, once both arrived.
fn announced(packet: &[u8]) -> io::Result<Option<(usize, usize)>> {
    let mut length = 0;
    for (at, byte) in packet.iter().skip(1).take(4).enumerate() {
        length |= usize::from(byte & 0x7f) << (7 * at);
        if byte & 0x80 == 0 {
            return Ok(Some((length, at + 2)));
        }
    }
    if packet.len() > 4 {
        return Err(invalid());
    }
    Ok(None)
}

fn field(body: &mut Vec<u8>, text: &str) -> io::Result<()> {
    let length = u16::try_from(text.len()).map_err(|_| invalid())?;
    body.extend_from_slice(&length.to_be_bytes());
    body.extend_from_slice(text.as_bytes());
    Ok(())
}

/// The packet with the sign-in and what follows it, or nothing while a part is missing.
fn signed(held: &[u8], sign_in: &SignIn) -> io::Result<Option<Vec<u8>>> {
    if held.first().is_some_and(|kind| *kind != CONNECT) || held.len() > LONGEST {
        return Err(invalid());
    }
    let Some((length, start)) = announced(held)? else {
        return Ok(None);
    };
    if start + length > LONGEST {
        return Err(invalid());
    }
    let Some(body) = held.get(start..start + length) else {
        return Ok(None);
    };
    let known = body.starts_with(b"\0\x04MQTT\x04");
    let mut body = body.to_vec();
    match body.get_mut(7) {
        Some(flags) if known && *flags & SIGNED == 0 => *flags |= SIGNED,
        _ => return Err(invalid()),
    }
    field(&mut body, &sign_in.user)?;
    field(&mut body, &sign_in.password)?;
    let mut packet = vec![CONNECT];
    let mut left = body.len();
    loop {
        let more = left > 0x7f;
        packet.push((left & 0x7f) as u8 | if more { 0x80 } else { 0 });
        left >>= 7;
        if !more {
            break;
        }
    }
    packet.extend_from_slice(&body);
    packet.extend_from_slice(&held[start + length..]);
    Ok(Some(packet))
}

impl<S: Duplex> AsyncWrite for Joining<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        if let Some(sign_in) = &this.sign_in {
            this.held.extend_from_slice(bytes);
            if let Some(packet) = signed(&this.held, sign_in)? {
                this.held = packet;
                this.sign_in = None;
            }
            return Poll::Ready(Ok(bytes.len()));
        }
        ready!(this.drain(context))?;
        Pin::new(&mut this.stream).poll_write(context, bytes)
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.sign_in.is_none() {
            ready!(this.drain(context))?;
        }
        Pin::new(&mut this.stream).poll_flush(context)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.sign_in.is_none() {
            ready!(this.drain(context))?;
        }
        Pin::new(&mut this.stream).poll_shutdown(context)
    }
}

impl<S: Duplex> AsyncRead for Joining<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().stream).poll_read(context, buffer)
    }
}
