//! Streams of packs that are not HTTP.
//!
//! Encryption and sign-in belong to the owner of the connection, so everything that a pack writes
//! can be searched. Each piece is searched, charged and recorded before it is sent.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::inspect::{inspect_message, Source};
use super::open::GuardedStream;
use super::{Admitted, Carried, EgressAction, EgressEvent, OutboundProxy, Passage, Route, Subject};
use crate::client::Error;
use crate::egressd::Renewer;
use crate::fault::{Fault, FaultKind};
use crate::permit::EgressScope;
use crate::policy::{Refusal, Rule};
use crate::stream::{self, StreamProtocol};

const LONGEST_READ: usize = 1024 * 1024;

/// An open stream. It ends when permits are withdrawn.
pub struct EgressWire {
    stream: GuardedStream,
    proxy: Arc<OutboundProxy>,
    renewer: Option<Renewer>,
    subject: Subject,
    scope: EgressScope,
}

impl fmt::Debug for EgressWire {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("EgressWire")
            .field("origin", &self.scope.origin())
            .finish_non_exhaustive()
    }
}

impl OutboundProxy {
    pub(crate) async fn open_wire(
        self: Arc<Self>,
        passage: Passage,
        protocol: StreamProtocol,
    ) -> Result<EgressWire, Error> {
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
                let url = call.request.url();
                let sign_in = call
                    .credential
                    .as_deref()
                    .map(|name| self.vault.sign_in(name, url))
                    .transpose()?;
                let stream = tokio::select! {
                    biased;
                    () = lease.revoked() => return Err(Fault::revoked().into()),
                    stream = stream::open(url, protocol, sign_in) => stream?,
                };
                (GuardedStream::new(stream, held), None)
            }
        };
        Ok(EgressWire {
            stream,
            proxy: self,
            renewer,
            subject,
            scope,
        })
    }
}

impl EgressWire {
    /// Sends a piece, declared with what it was made from. A piece that holds a secret is refused,
    /// and the stream stays open.
    pub async fn send(&mut self, piece: &[u8], carried: Carried) -> Result<(), Error> {
        if let Err(refusal) = self.judge(piece, carried) {
            let error = self.subject.denied(refusal).into();
            self.proxy.refused(&self.subject, &error).await;
            return Err(error);
        }
        let bytes = piece.len() as u64;
        let permit = self.proxy.extend(&self.scope, bytes).map_err(Fault::from)?;
        let event = EgressEvent {
            permit: Some(permit.id()),
            bytes,
            ..self
                .subject
                .event(&self.proxy, EgressAction::Send, "piece".to_owned())
        };
        self.proxy
            .record(event)
            .await
            .map_err(|refusal| self.subject.denied(refusal))?;
        if let Some(renewer) = &self.renewer {
            renewer.renew(&permit).await?;
        }
        self.stream.held().add_bytes(bytes);
        self.stream
            .write_all(piece)
            .await
            .map_err(|error| failure(&error))?;
        self.stream.flush().await.map_err(|error| failure(&error))
    }

    fn judge(&self, piece: &[u8], carried: Carried) -> Result<(), Refusal> {
        if carried.private_data && carried.tainted_input {
            return Err(Refusal::TaintedPrivate);
        }
        let purpose = self.scope.purpose();
        if piece.len() as u64 > Rule::of(purpose).max_body {
            return Err(Refusal::BodySize);
        }
        // WHY: a changed piece would no longer have the length that its protocol announced.
        match inspect_message(piece, purpose, &self.proxy.vault)? {
            Some(_) => Err(Refusal::Secret),
            None => Ok(()),
        }
    }

    /// What arrived, at most `length` bytes. Nothing when `wait` is over first.
    ///
    /// The end of the stream is an error, so that nobody waits for more.
    pub async fn receive(&mut self, length: usize, wait: Duration) -> Result<Vec<u8>, Error> {
        let mut buffer = vec![0; length.clamp(1, LONGEST_READ)];
        let arrived = tokio::time::timeout(wait, self.stream.read(&mut buffer)).await;
        let Ok(arrived) = arrived else {
            return Ok(Vec::new());
        };
        let read = arrived.map_err(|error| failure(&error))?;
        if read == 0 {
            return Err(Fault::new(FaultKind::Body, "the server ended the stream").into());
        }
        buffer.truncate(read);
        Ok(buffer)
    }

    pub async fn close(mut self) -> Result<(), Error> {
        self.stream
            .shutdown()
            .await
            .map_err(|error| failure(&error))
    }
}

fn failure(error: &std::io::Error) -> Error {
    let fault = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<Fault>())
        .cloned();
    fault
        .unwrap_or_else(|| Fault::new(FaultKind::Body, error.to_string()))
        .into()
}
