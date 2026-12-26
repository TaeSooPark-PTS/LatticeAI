//! Reaching a device through a relay that both can connect to.
//!
//! The relay gets frames of one fixed size. Inside is mutual TLS between the two devices, so it
//! learns neither content nor names, only that two keys exchange frames.

use std::sync::Arc;

use lattice_base::resource::tasks;
use lattice_base::resource::WorkClass;
use quinn::rustls::pki_types::ServerName;
use tokio::io::{split, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio_rustls::{TlsAcceptor, TlsConnector};

use crate::identity::{DeviceKey, CERTIFICATE_NAME};
use crate::link::{Link, Stream};
use crate::tls;
use crate::{Error, HardwareKey, Id, Result};

/// The size of every frame that the relay sees.
pub const FRAME: usize = 16_384;
const ROOM: usize = FRAME - 2;
const HANDSHAKE_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// The room of two devices at a relay, as its operator set it up.
#[derive(Clone, PartialEq, Eq)]
pub struct Room {
    pub session: Id,
    pub token: Id,
}

impl std::fmt::Debug for Room {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Room")
    }
}

/// Which of the two devices asks on a relayed connection. The other one answers.
pub fn calls(own: Id, peer: Id) -> bool {
    own < peer
}

/// Joins the room over `stream` and proves both devices to each other inside it.
pub async fn join(
    mut stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    key: &DeviceKey,
    peer: Id,
    room: &Room,
) -> Result<Link> {
    let own = key.public();
    let header = [room.session, own, peer, room.token].concat();
    let proof = key.sign(&[b"zk-relay.v1".as_slice(), &header].concat())?;
    let cut = |_| Error::Unreachable;
    stream.write_all(&header).await.map_err(cut)?;
    stream.write_all(&proof.to_bytes()).await.map_err(cut)?;
    stream.flush().await.map_err(cut)?;
    let near = padded(stream);
    let secured = async {
        let secured: Box<dyn Stream> = if calls(own, peer) {
            let config = Arc::new(tls::client(key, peer)?);
            let name = ServerName::try_from(CERTIFICATE_NAME).map_err(|_| Error::Invalid)?;
            let connector = TlsConnector::from(config);
            Box::new(connector.connect(name, near).await.map_err(cut)?)
        } else {
            let config = Arc::new(tls::server(key, Arc::new(move |id| id == peer))?);
            Box::new(TlsAcceptor::from(config).accept(near).await.map_err(cut)?)
        };
        Ok(secured)
    };
    let secured = tokio::time::timeout(HANDSHAKE_LIMIT, secured)
        .await
        .map_err(|_| Error::Unreachable)??;
    Ok(Link::over_relay(peer, secured))
}

/// Puts everything into frames of one size and takes it out again.
fn padded(far: impl AsyncRead + AsyncWrite + Send + 'static) -> tokio::io::DuplexStream {
    let (near, inner) = tokio::io::duplex(4 * FRAME);
    let (mut from_far, mut to_far) = split(far);
    let (mut from_near, mut to_near) = split(inner);
    tasks::spawn("device-relay-frames", WorkClass::Interactive, async move {
        let out = async {
            let mut frame = vec![0u8; FRAME];
            loop {
                let read = from_near.read(&mut frame[2..]).await?;
                if read == 0 {
                    return to_far.shutdown().await;
                }
                let size = u16::try_from(read).map_err(std::io::Error::other)?;
                frame[..2].copy_from_slice(&size.to_be_bytes());
                frame[2 + read..].fill(0);
                to_far.write_all(&frame).await?;
                to_far.flush().await?;
            }
        };
        let back = async {
            let mut frame = vec![0u8; FRAME];
            loop {
                from_far.read_exact(&mut frame).await?;
                let size = usize::from(u16::from_be_bytes([frame[0], frame[1]]));
                if size > ROOM {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                to_near.write_all(&frame[2..2 + size]).await?;
                to_near.flush().await?;
            }
        };
        // WHY: when one direction ends, the other has nobody to talk to. Both halves are dropped.
        let _: std::io::Result<()> = tokio::select! {
            ended = out => ended,
            ended = back => ended,
        };
    });
    near
}
