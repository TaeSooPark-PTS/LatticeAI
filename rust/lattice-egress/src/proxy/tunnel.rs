//! Streams of programs that this one started.
//!
//! What passes is encrypted by the program, so it is not searched for secrets. It is still
//! charged to permits and recorded block by block, and ends when permits are withdrawn.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{split, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::inspect::Source;
use super::open::GuardedStream;
use super::{Admitted, Carried, EgressAction, EgressEvent, OutboundProxy, Passage, Route, Subject};
use crate::client::Error;
use crate::dial;
use crate::egressd::Renewer;
use crate::fault::{Fault, FaultKind};
use crate::http_client::{HttpClientSpec, HttpPurpose};
use crate::permit::EgressScope;
use lattice_base::resource::tasks;
use lattice_base::resource::WorkClass;

/// What one permit lets a program send.
const BLOCK: u64 = 1024 * 1024;
const BLOCK_LIFE: Duration = Duration::from_secs(25);
const PIECE: usize = 16 * 1024;
const CONNECT_LIMIT: Duration = Duration::from_secs(30);

/// An open stream whose content only its two ends can read.
pub(crate) struct EgressTunnel {
    stream: GuardedStream,
    proxy: Arc<OutboundProxy>,
    renewer: Option<Renewer>,
    subject: Subject,
    scope: EgressScope,
}

impl OutboundProxy {
    pub(crate) async fn open_tunnel(
        self: Arc<Self>,
        passage: Passage,
    ) -> Result<EgressTunnel, Error> {
        let subject = Subject::of(&passage);
        let Admitted {
            call,
            permit,
            lease,
            held,
        } = self.admit(passage, Source::Caller).await?;
        let scope = call.scope().map_err(Fault::from)?;
        let (stream, renewer) = match &self.route {
            Route::Daemon(daemon) => {
                let (_, tunnel) = daemon.tunnel(call, &permit, &lease).await?;
                let tunnel = tunnel
                    .ok_or_else(|| Fault::new(FaultKind::Connect, "the server gave no stream"))?;
                let renewer = Some(tunnel.renewer());
                (GuardedStream::new(tunnel, held), renewer)
            }
            Route::Direct(_) => {
                let stream = tokio::select! {
                    biased;
                    () = lease.revoked() => return Err(Fault::revoked().into()),
                    stream = dial::connect(call.request.url(), CONNECT_LIMIT) => stream?,
                };
                (GuardedStream::new(stream, held), None)
            }
        };
        Ok(EgressTunnel {
            stream,
            proxy: self,
            renewer,
            subject,
            scope,
        })
    }
}

impl EgressTunnel {
    /// Carries bytes both ways until the server ends the stream or a permit is refused.
    pub(crate) async fn carry(self, near: impl AsyncRead + AsyncWrite) -> Result<(), Error> {
        let Self {
            stream,
            proxy,
            renewer,
            subject,
            scope,
        } = self;
        let meter = Meter {
            proxy,
            renewer,
            subject,
            scope,
            left: 0,
            since: Instant::now(),
        };
        let (mut from_server, mut to_server) = split(stream);
        let (mut from_program, mut to_program) = split(near);
        let up = async {
            let mut meter = meter;
            let mut piece = vec![0u8; PIECE];
            loop {
                let read = from_program
                    .read(&mut piece)
                    .await
                    .map_err(|error| cut(&error))?;
                if read == 0 {
                    return to_server.shutdown().await.map_err(|error| cut(&error));
                }
                meter.pay(read as u64).await?;
                to_server
                    .write_all(&piece[..read])
                    .await
                    .map_err(|error| cut(&error))?;
                to_server.flush().await.map_err(|error| cut(&error))?;
            }
        };
        let down = async {
            tokio::io::copy(&mut from_server, &mut to_program)
                .await
                .map_err(|error| cut(&error))?;
            to_program.shutdown().await.map_err(|error| cut(&error))
        };
        tokio::pin!(up, down);
        tokio::select! {
            ended = &mut down => ended,
            ended = &mut up => {
                ended?;
                down.await
            }
        }
    }
}

fn cut(error: &std::io::Error) -> Error {
    Fault::new(FaultKind::Body, error.to_string()).into()
}

struct Meter {
    proxy: Arc<OutboundProxy>,
    renewer: Option<Renewer>,
    subject: Subject,
    scope: EgressScope,
    left: u64,
    since: Instant,
}

impl Meter {
    /// Pays for the next bytes, with a new permit and a new record when the last one is used up.
    async fn pay(&mut self, bytes: u64) -> Result<(), Error> {
        if self.left < bytes || self.since.elapsed() > BLOCK_LIFE {
            let permit = self.proxy.extend(&self.scope, BLOCK).map_err(Fault::from)?;
            let event = EgressEvent {
                permit: Some(permit.id()),
                bytes: BLOCK,
                ..self.subject.event(
                    &self.proxy,
                    EgressAction::Send,
                    "up to this much".to_owned(),
                )
            };
            self.proxy
                .record(event)
                .await
                .map_err(|refusal| self.subject.denied(refusal))?;
            if let Some(renewer) = &self.renewer {
                renewer.renew(&permit).await?;
            }
            self.left = BLOCK;
            self.since = Instant::now();
        }
        self.left -= bytes;
        Ok(())
    }
}

/// The near end of a stream through a relay. It ends when permits are withdrawn.
pub type RelayStream = tokio::io::DuplexStream;

const RELAY_BUFFER: usize = 64 * 1024;

/// Opens a stream to a relay that the owner configured, on this proxy or the installed one.
///
/// The caller encrypts what it writes for the device behind the relay.
pub async fn open_relay(
    relay: &reqwest::Url,
    proxy: Option<Arc<OutboundProxy>>,
) -> Result<RelayStream, Error> {
    let client = HttpClientSpec::new(HttpPurpose::DeviceRelay)
        .bypass_proxy()
        .build()
        .map_err(|error| Fault::new(FaultKind::Request, error.to_string()))?
        .for_origin(relay.as_str());
    let client = match proxy {
        Some(proxy) => client.through(proxy),
        None => client,
    };
    let tunnel = client
        .open_tunnel(relay.clone(), Carried::default())
        .await?;
    let (near, far) = tokio::io::duplex(RELAY_BUFFER);
    tasks::spawn("device-relay-stream", WorkClass::Interactive, async move {
        // WHY: the caller learns of the end from its half of the stream.
        let _ = tunnel.carry(far).await;
    });
    Ok(near)
}
