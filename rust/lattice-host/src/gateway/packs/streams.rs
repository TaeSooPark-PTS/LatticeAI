//! Streams that packs open to the outside. All of them go through the outbound proxy.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lattice_base::runtime::lock;
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::proxy::{Carried, EgressSocket, EgressWire, SocketMessage};
use lattice_egress::stream::StreamProtocol as Spoken;
use lattice_egress::Error;
use lattice_packs::services::Caller;
use lattice_plugin_api::types::{
    ErrorCode, PackError, PackResult, StreamId, StreamProtocol, StreamRequest,
};
use tokio::runtime::Handle;

use super::sign_ins::{web, Entry, SignIns};

const OPEN_LIMIT: Duration = Duration::from_secs(30);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const CLOSE_LIMIT: Duration = Duration::from_secs(2);
const MOST_OPEN: usize = 64;

/// A pack reads its own records before it writes, so its content counts as private.
const CARRIED: Carried = Carried {
    private_data: true,
    tainted_input: false,
};

enum Open {
    Socket {
        socket: Box<EgressSocket>,
        /// The rest of a message that was longer than the pack asked for.
        rest: Vec<u8>,
    },
    Wire(Box<EgressWire>),
}

/// The open streams of all packs.
#[derive(Default)]
pub struct Streams {
    open: Mutex<BTreeMap<u32, Arc<Mutex<Open>>>>,
    next: AtomicU32,
}

fn failed(error: Error) -> PackError {
    let code = if error.denied().is_some() {
        ErrorCode::Denied
    } else if error.is_timeout() {
        ErrorCode::TimedOut
    } else {
        ErrorCode::Unavailable
    };
    PackError::new(code, error.without_url().to_string())
}

fn ended() -> PackError {
    PackError::new(ErrorCode::Unavailable, "the server ended the stream")
}

async fn socket(request: &StreamRequest, sign_in: Option<Entry>) -> PackResult<EgressSocket> {
    let url = web(&request.address)
        .ok_or_else(|| PackError::invalid("give the address as wss://host/path").at("/address"))?;
    let client = HttpClientSpec::new(HttpPurpose::Pack)
        .refuse_redirects()
        .timeout(OPEN_LIMIT)
        .build()
        .map_err(|error| PackError::new(ErrorCode::Unavailable, error.to_string()))?
        .for_origin(url.as_str());
    let mut opening = client.get(url).carrying(CARRIED);
    for (name, value) in &request.headers {
        opening = opening.header(name.as_str(), value.as_str());
    }
    opening = match sign_in {
        None => opening,
        Some(Entry::Key {
            header,
            prefix,
            value,
        }) => opening.secret(header, prefix, value),
        Some(Entry::Password { .. }) => {
            return Err(PackError::invalid("this service needs a key"));
        }
    };
    opening.open_socket().await.map_err(failed)
}

async fn wire(
    request: &StreamRequest,
    spoken: Spoken,
    sign_in: Option<Entry>,
) -> PackResult<EgressWire> {
    let url = spoken
        .url(&request.address)
        .ok_or_else(|| PackError::invalid("give the address as host:port").at("/address"))?;
    let sign_in = match &sign_in {
        None => None,
        Some(Entry::Password { user, password }) => Some((user.as_str(), password.as_str())),
        Some(Entry::Key { .. }) => {
            return Err(PackError::invalid(
                "this server needs a name and a password",
            ));
        }
    };
    let client = HttpClientSpec::new(HttpPurpose::PackStream)
        .build()
        .map_err(|error| PackError::new(ErrorCode::Unavailable, error.to_string()))?
        .for_origin(url.as_str());
    let opened = client.open_wire(url, spoken, sign_in, CARRIED).await;
    opened.map_err(failed)
}

impl Streams {
    pub fn open(
        &self,
        runtime: &Handle,
        sign_ins: &SignIns,
        caller: &Caller,
        pack: &str,
        request: &StreamRequest,
    ) -> PackResult<StreamId> {
        if lock(&self.open).len() >= MOST_OPEN {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "too many streams are open",
            ));
        }
        let sign_in = request
            .credential
            .as_deref()
            .map(|name| sign_ins.find(caller, pack, name, &request.address))
            .transpose()?;
        let spoken = match request.protocol {
            StreamProtocol::WebSocket => None,
            StreamProtocol::Imap => Some(Spoken::Imap),
            StreamProtocol::Smtp => Some(Spoken::Smtp),
            StreamProtocol::Mqtt => Some(Spoken::Mqtt),
            StreamProtocol::Tls => Some(Spoken::Tls),
        };
        let open = runtime.block_on(async {
            Ok::<_, PackError>(match spoken {
                None => Open::Socket {
                    socket: Box::new(socket(request, sign_in).await?),
                    rest: Vec::new(),
                },
                Some(spoken) => Open::Wire(Box::new(wire(request, spoken, sign_in).await?)),
            })
        })?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        lock(&self.open).insert(id, Arc::new(Mutex::new(open)));
        Ok(StreamId(id))
    }

    fn find(&self, stream: StreamId) -> PackResult<Arc<Mutex<Open>>> {
        lock(&self.open)
            .get(&stream.0)
            .cloned()
            .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such stream"))
    }

    pub fn read(
        &self,
        runtime: &Handle,
        stream: StreamId,
        length: u32,
        wait_ms: u32,
    ) -> PackResult<Vec<u8>> {
        let open = self.find(stream)?;
        let mut open = lock(&open);
        let length = usize::try_from(length).unwrap_or(usize::MAX).max(1);
        let wait = Duration::from_millis(wait_ms.into()).min(LONGEST_WAIT);
        match &mut *open {
            Open::Wire(wire) => runtime.block_on(wire.receive(length, wait)).map_err(failed),
            Open::Socket { socket, rest } => {
                if rest.is_empty() {
                    let next = async { tokio::time::timeout(wait, socket.next()).await };
                    *rest = match runtime.block_on(next) {
                        Err(_) => return Ok(Vec::new()),
                        Ok(None) => return Err(ended()),
                        Ok(Some(Err(error))) => return Err(failed(error)),
                        Ok(Some(Ok(SocketMessage::Text(text)))) => text.into_bytes(),
                        Ok(Some(Ok(SocketMessage::Binary(bytes)))) => bytes,
                    };
                }
                let left = rest.split_off(length.min(rest.len()));
                Ok(std::mem::replace(rest, left))
            }
        }
    }

    /// Sends bytes. For a WebSocket they are one message, which is text when it can be.
    pub fn write(&self, runtime: &Handle, stream: StreamId, bytes: &[u8]) -> PackResult<()> {
        let open = self.find(stream)?;
        let mut open = lock(&open);
        let sent = match &mut *open {
            Open::Wire(wire) => runtime.block_on(wire.send(bytes, CARRIED)),
            Open::Socket { socket, .. } => {
                let message = String::from_utf8(bytes.to_vec()).map_or_else(
                    |error| SocketMessage::Binary(error.into_bytes()),
                    SocketMessage::Text,
                );
                runtime.block_on(socket.send(message, CARRIED))
            }
        };
        sent.map_err(failed)
    }

    pub fn close(&self, runtime: &Handle, stream: StreamId) -> PackResult<()> {
        let open = lock(&self.open)
            .remove(&stream.0)
            .ok_or_else(|| PackError::new(ErrorCode::NotFound, "no such stream"))?;
        let Some(open) = Arc::into_inner(open) else {
            return Ok(());
        };
        let open = open
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let closing = async {
            match open {
                Open::Wire(wire) => wire.close().await,
                Open::Socket { socket, .. } => socket.close().await,
            }
        };
        // WHY: the connection is dropped either way, and a server that is gone cannot say goodbye.
        let _ = runtime.block_on(async { tokio::time::timeout(CLOSE_LIMIT, closing).await });
        Ok(())
    }
}
