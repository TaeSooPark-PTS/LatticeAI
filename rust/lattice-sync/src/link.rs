//! Authenticated calls between two devices, over QUIC on the local network or through a relay.

use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use lattice_egress::proxy::PairedSocket;
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use quinn::rustls::pki_types::CertificateDer;
use quinn::{Connection, Endpoint, EndpointConfig, IdleTimeout, TokioRuntime, TransportConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::identity::{DeviceKey, CERTIFICATE_NAME};
use crate::socket::QuicSocket;
use crate::tls::{self, Gate};
use crate::{Error, HardwareKey, Id, Result};

/// The largest message, big enough for one block of a file or of a workspace.
pub const MAX_MESSAGE: usize = 24 * 1024 * 1024;
const CALL_LIMIT: Duration = Duration::from_secs(60);
const CONNECT_LIMIT: Duration = Duration::from_secs(8);
const IDLE_MS: u32 = 20_000;
const REFUSED: &str = "refused";
const EXPORTER: &[u8] = b"EXPORTER-lattice-pair-v1";

/// One question or answer: what it is, its fields, and its large parts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    pub kind: String,
    pub head: Value,
    pub parts: Vec<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct Head {
    kind: String,
    head: Value,
    sizes: Vec<usize>,
}

impl Message {
    pub fn new(kind: &str, head: Value) -> Self {
        Self {
            kind: kind.to_owned(),
            head,
            parts: Vec::new(),
        }
    }

    pub fn with_parts(mut self, parts: Vec<Vec<u8>>) -> Self {
        self.parts = parts;
        self
    }

    /// The first large part, or nothing at all.
    pub fn body(&self) -> &[u8] {
        self.parts.first().map_or(&[], Vec::as_slice)
    }

    fn encode(&self) -> Result<Vec<u8>> {
        let head = serde_json::to_vec(&Head {
            kind: self.kind.clone(),
            head: self.head.clone(),
            sizes: self.parts.iter().map(Vec::len).collect(),
        })
        .map_err(|_| Error::Invalid)?;
        let size = u32::try_from(head.len()).map_err(|_| Error::Invalid)?;
        let mut bytes = size.to_be_bytes().to_vec();
        bytes.extend(head);
        for part in &self.parts {
            bytes.extend(part);
        }
        if bytes.len() > MAX_MESSAGE {
            return Err(Error::Invalid);
        }
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let (size, rest) = bytes.split_at_checked(4).ok_or(Error::Invalid)?;
        let size = u32::from_be_bytes(size.try_into().map_err(|_| Error::Invalid)?);
        let size = usize::try_from(size).map_err(|_| Error::Invalid)?;
        let (head, mut rest) = rest.split_at_checked(size).ok_or(Error::Invalid)?;
        let head: Head = serde_json::from_slice(head).map_err(|_| Error::Invalid)?;
        let mut parts = Vec::with_capacity(head.sizes.len().min(4096));
        for size in head.sizes {
            let (part, after) = rest.split_at_checked(size).ok_or(Error::Invalid)?;
            parts.push(part.to_vec());
            rest = after;
        }
        if !rest.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            kind: head.kind,
            head: head.head,
            parts,
        })
    }
}

pub(crate) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

enum Wire {
    Quic(Connection),
    /// One stream that both sides use in turns: one calls, the other answers.
    Relay(Box<Mutex<Option<Box<dyn Stream>>>>),
}

pub type Answer<'a> = Pin<Box<dyn Future<Output = Result<Message>> + Send + 'a>>;

/// Answers the calls of one device.
pub trait Handler: Send + Sync {
    fn answer<'a>(&'a self, link: &'a Link, message: Message) -> Answer<'a>;
}

/// An open connection to a device whose key was proven.
pub struct Link {
    peer: Id,
    wire: Wire,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Link")
            .field("peer", &crate::hex_id(self.peer))
            .field("relayed", &matches!(self.wire, Wire::Relay(_)))
            .finish()
    }
}

impl Link {
    fn over_quic(connection: Connection) -> Result<Self> {
        let identity = connection.peer_identity().ok_or(Error::Denied)?;
        let chain = identity
            .downcast::<Vec<CertificateDer<'static>>>()
            .map_err(|_| Error::Denied)?;
        Ok(Self {
            peer: tls::device_of(chain.first().ok_or(Error::Denied)?)?,
            wire: Wire::Quic(connection),
        })
    }

    pub(crate) fn over_relay(peer: Id, stream: Box<dyn Stream>) -> Self {
        Self {
            peer,
            wire: Wire::Relay(Box::new(Mutex::new(Some(stream)))),
        }
    }

    pub fn peer(&self) -> Id {
        self.peer
    }

    /// Where the other device is, when nothing is in between.
    pub fn address(&self) -> Option<SocketAddr> {
        match &self.wire {
            Wire::Quic(connection) => Some(connection.remote_address()),
            Wire::Relay(_) => None,
        }
    }

    /// A value that only the two ends of this connection know.
    pub fn exporter(&self) -> Result<Id> {
        let Wire::Quic(connection) = &self.wire else {
            return Err(Error::Denied);
        };
        let mut value = [0; 32];
        connection
            .export_keying_material(&mut value, EXPORTER, b"")
            .map_err(|_| Error::Invalid)?;
        Ok(value)
    }

    pub async fn call(&self, message: &Message) -> Result<Message> {
        self.call_within(message, CALL_LIMIT).await
    }

    pub async fn call_within(&self, message: &Message, limit: Duration) -> Result<Message> {
        let bytes = message.encode()?;
        let answer = tokio::time::timeout(limit, self.ask(&bytes))
            .await
            .map_err(|_| Error::Unreachable)??;
        let answer = Message::decode(&answer)?;
        if answer.kind == REFUSED {
            return Err(Error::Denied);
        }
        Ok(answer)
    }

    async fn ask(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        match &self.wire {
            Wire::Quic(connection) => {
                let (mut send, mut receive) = connection.open_bi().await.map_err(cut)?;
                send.write_all(bytes).await.map_err(cut)?;
                send.finish().map_err(cut)?;
                receive.read_to_end(MAX_MESSAGE).await.map_err(cut)
            }
            Wire::Relay(stream) => {
                let mut slot = stream.lock().await;
                // WHY: a call that is dropped halfway leaves the stream out of step, so it is taken
                // out first and only put back once the answer is whole.
                let mut stream = slot.take().ok_or(Error::Unreachable)?;
                write_frame(&mut stream, bytes).await?;
                let answer = read_frame(&mut stream).await?;
                *slot = Some(stream);
                Ok(answer)
            }
        }
    }

    /// Answers calls until the other side ends the connection or `handler` is dropped.
    pub async fn serve(&self, handler: &dyn Handler) -> Result<()> {
        loop {
            match &self.wire {
                Wire::Quic(connection) => {
                    let (mut send, mut receive) = connection.accept_bi().await.map_err(cut)?;
                    let bytes = receive.read_to_end(MAX_MESSAGE).await.map_err(cut)?;
                    let answer = self.reply(handler, &bytes).await?;
                    send.write_all(&answer).await.map_err(cut)?;
                    send.finish().map_err(cut)?;
                }
                Wire::Relay(stream) => {
                    let mut slot = stream.lock().await;
                    let mut stream = slot.take().ok_or(Error::Unreachable)?;
                    let bytes = read_frame(&mut stream).await?;
                    let answer = self.reply(handler, &bytes).await?;
                    write_frame(&mut stream, &answer).await?;
                    *slot = Some(stream);
                }
            }
        }
    }

    async fn reply(&self, handler: &dyn Handler, bytes: &[u8]) -> Result<Vec<u8>> {
        let answer = match Message::decode(bytes) {
            Ok(message) => handler.answer(self, message).await,
            Err(error) => Err(error),
        };
        answer
            .unwrap_or_else(|_| Message::new(REFUSED, Value::Null))
            .encode()
    }

    /// Ends the connection at once, for example because the device was revoked.
    pub fn close(&self) {
        if let Wire::Quic(connection) = &self.wire {
            connection.close(1u32.into(), b"closed");
        }
    }

    pub fn is_closed(&self) -> bool {
        match &self.wire {
            Wire::Quic(connection) => connection.close_reason().is_some(),
            Wire::Relay(stream) => stream.try_lock().is_ok_and(|slot| slot.is_none()),
        }
    }
}

fn cut<E>(_: E) -> Error {
    Error::Unreachable
}

async fn write_frame(stream: &mut Box<dyn Stream>, bytes: &[u8]) -> Result<()> {
    let size = u32::try_from(bytes.len()).map_err(|_| Error::Invalid)?;
    stream.write_all(&size.to_be_bytes()).await.map_err(cut)?;
    stream.write_all(bytes).await.map_err(cut)?;
    stream.flush().await.map_err(cut)
}

async fn read_frame(stream: &mut Box<dyn Stream>) -> Result<Vec<u8>> {
    let mut size = [0; 4];
    stream.read_exact(&mut size).await.map_err(cut)?;
    let size = usize::try_from(u32::from_be_bytes(size)).map_err(|_| Error::Invalid)?;
    if size > MAX_MESSAGE {
        return Err(Error::Invalid);
    }
    let mut bytes = Vec::new();
    let read = stream
        .take(size as u64)
        .read_to_end(&mut bytes)
        .await
        .map_err(cut)?;
    if read == size {
        Ok(bytes)
    } else {
        Err(Error::Unreachable)
    }
}

/// The one place where this device listens for others and calls them.
pub struct Door {
    endpoint: Endpoint,
    socket: Arc<PairedSocket>,
    key: DeviceKey,
}

impl std::fmt::Debug for Door {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.socket.fmt(formatter)
    }
}

fn transport() -> Arc<TransportConfig> {
    let mut transport = TransportConfig::default();
    transport
        .max_idle_timeout(Some(IdleTimeout::from(quinn::VarInt::from_u32(IDLE_MS))))
        .max_concurrent_uni_streams(0u32.into())
        .max_concurrent_bidi_streams(8u32.into());
    Arc::new(transport)
}

impl Door {
    /// Listens on `socket` for the devices that `gate` lets in.
    pub fn open(socket: PairedSocket, key: DeviceKey, gate: Gate) -> Result<Self> {
        let crypto =
            QuicServerConfig::try_from(tls::server(&key, gate)?).map_err(|_| Error::Invalid)?;
        let mut server = quinn::ServerConfig::with_crypto(Arc::new(crypto));
        server.transport_config(transport()).max_incoming(32);
        let socket = Arc::new(socket);
        let endpoint = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            Some(server),
            Arc::new(QuicSocket(Arc::clone(&socket))),
            Arc::new(TokioRuntime),
        )
        .map_err(|_| Error::Unreachable)?;
        Ok(Self {
            endpoint,
            socket,
            key,
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        self.socket.local_addr().map_err(cut)
    }

    /// Whether the permission to send was withdrawn, which ends this door for good.
    pub fn is_closed(&self) -> bool {
        self.socket.is_closed()
    }

    /// Calls the device `peer` at an address on this machine or the local network.
    pub async fn dial(&self, to: SocketAddr, peer: Id) -> Result<Link> {
        if peer == self.key.public() {
            return Err(Error::Denied);
        }
        self.socket.approve(to).map_err(|_| Error::Denied)?;
        let crypto = QuicClientConfig::try_from(tls::client(&self.key, peer)?)
            .map_err(|_| Error::Invalid)?;
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        config.transport_config(transport());
        let connecting = self
            .endpoint
            .connect_with(config, to, CERTIFICATE_NAME)
            .map_err(cut)?;
        let connection = tokio::time::timeout(CONNECT_LIMIT, connecting)
            .await
            .map_err(cut)?
            .map_err(cut)?;
        Link::over_quic(connection)
    }

    /// The next device that calls, before its handshake. Nothing once the door is closed.
    pub async fn knock(&self) -> Option<Knock> {
        self.endpoint.accept().await.map(Knock)
    }

    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"off");
    }

    /// Waits until the closing messages are out.
    pub async fn wait_closed(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(1), self.endpoint.wait_idle()).await;
    }
}

/// A caller whose key is not proven yet.
pub struct Knock(quinn::Incoming);

impl Knock {
    /// Finishes the handshake, which fails for every device that the gate does not know.
    pub async fn admit(self) -> Result<Link> {
        let connecting = self.0.accept().map_err(cut)?;
        let connection = tokio::time::timeout(CONNECT_LIMIT, connecting)
            .await
            .map_err(cut)?
            .map_err(cut)?;
        Link::over_quic(connection)
    }
}
