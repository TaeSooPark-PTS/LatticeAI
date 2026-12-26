//! The daemon's side: judges permits, opens connections, and closes them all
//! before it confirms a revocation.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use lattice_base::runtime::lock;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, Semaphore};
use tokio::task::AbortHandle;

use super::wire::{
    broken, chunk_length, packet, read_frame, Answer, Content, Fields, FromDaemon, Opening,
    ToDaemon, CHUNK_BYTES, PROTOCOL, WINDOW,
};
use crate::credentials::Vault;
use crate::dial::{connect, head_bytes, Dialer};
use crate::fault::{Fault, FaultKind};
use crate::http_client::Shape;
use crate::permit::SessionClock;
use crate::permit::{EgressPermit, EgressScope, PermitBook, PermitRefusal, PermitTerms};
use crate::policy::{self, Outgoing, Rule};
use crate::stream::{self, Duplex};

/// How long the connections have to close before the confirmation is due.
const CLOSE_LIMIT: Duration = Duration::from_millis(8);

pub(super) const CONNECT_LIMIT: Duration = Duration::from_secs(30);

const MAX_STREAMS: usize = 256;

/// Serves the host on standard input and output until either ends.
pub fn run() -> ExitCode {
    match serve(&mut io::stdin().lock(), io::stdout()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

type Output = Mutex<Box<dyn Write + Send>>;

struct Daemon {
    output: Output,
    book: Mutex<PermitBook>,
    clock: SessionClock,
    vault: Vault,
    dialer: Dialer,
    streams: Mutex<HashMap<u64, Inbound>>,
}

/// What the host can still say about an open stream.
struct Inbound {
    uploads: mpsc::Sender<Upload>,
    window: Arc<Semaphore>,
    task: AbortHandle,
}

enum Upload {
    Chunk(Bytes),
    End,
    Renewed(EgressPermit),
}

fn serve(input: &mut impl Read, output: impl Write + Send + 'static) -> Result<(), Fault> {
    let Some(ToDaemon::Hello { protocol, terms }) = read_frame(input)? else {
        return Err(broken("the host did not greet"));
    };
    if protocol != PROTOCOL {
        return Err(broken("the host speaks another protocol"));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(broken)?;
    let daemon = Arc::new(Daemon::new(terms, Box::new(output)));
    daemon.say(&FromDaemon::Ready {
        protocol: PROTOCOL,
        pid: std::process::id(),
    })?;
    let ended = daemon.listen(input, &runtime);
    let closed = lock(&daemon.streams).len();
    runtime.shutdown_timeout(CLOSE_LIMIT);
    if ended? {
        daemon.say(&FromDaemon::Revoked { closed })?;
    }
    Ok(())
}

impl Daemon {
    fn new(terms: PermitTerms, output: Box<dyn Write + Send>) -> Self {
        Self {
            output: Mutex::new(output),
            clock: SessionClock::starting_at(terms.clock_ms),
            book: Mutex::new(PermitBook::new(
                terms.key,
                terms.policy_epoch,
                terms.generation,
            )),
            vault: Vault::default(),
            dialer: Dialer::default(),
            streams: Mutex::default(),
        }
    }

    fn say(&self, frame: &FromDaemon) -> Result<(), Fault> {
        self.write(&packet(frame, &[])?)
    }

    /// Writes whole packets only, so that a revocation never cuts one in half.
    fn write(&self, packet: &[u8]) -> Result<(), Fault> {
        let mut output = lock(&self.output);
        output.write_all(packet).map_err(broken)?;
        output.flush().map_err(broken)
    }

    /// Follows the host until it revokes (`true`) or goes away (`false`).
    fn listen(self: &Arc<Self>, input: &mut impl Read, runtime: &Runtime) -> Result<bool, Fault> {
        while let Some(frame) = read_frame(input)? {
            match frame {
                ToDaemon::Hello { .. } => return Err(broken("the host greeted twice")),
                ToDaemon::Keep(credential) => self.vault.put(credential),
                ToDaemon::Open(opening) => self.open(*opening, runtime)?,
                ToDaemon::Up { id, len } => {
                    let mut content = vec![0u8; chunk_length(len)?];
                    input.read_exact(&mut content).map_err(broken)?;
                    self.hand_over(id, Upload::Chunk(content.into()))?;
                }
                ToDaemon::UpEnd { id } => self.hand_over(id, Upload::End)?,
                ToDaemon::Renew {
                    id,
                    clock_ms,
                    permit,
                } => {
                    self.clock.catch_up(clock_ms);
                    self.hand_over(id, Upload::Renewed(permit))?;
                }
                ToDaemon::Took { id, chunks } => {
                    if let Some(stream) = lock(&self.streams).get(&id) {
                        stream.window.add_permits(chunks.min(WINDOW));
                    }
                }
                ToDaemon::Close { id } => {
                    if let Some(stream) = lock(&self.streams).remove(&id) {
                        stream.task.abort();
                    }
                }
                ToDaemon::Revoke => return Ok(true),
            }
        }
        Ok(false)
    }

    fn hand_over(&self, id: u64, upload: Upload) -> Result<(), Fault> {
        let streams = lock(&self.streams);
        let Some(stream) = streams.get(&id) else {
            return Ok(());
        };
        match stream.uploads.try_send(upload) {
            Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => {
                Err(broken("the host sent too much at once"))
            }
        }
    }

    fn open(self: &Arc<Self>, opening: Opening, runtime: &Runtime) -> Result<(), Fault> {
        let id = opening.id;
        self.clock.catch_up(opening.clock_ms);
        let mut streams = lock(&self.streams);
        if streams.len() >= MAX_STREAMS || streams.contains_key(&id) {
            drop(streams);
            return self.say(&FromDaemon::Failed {
                id,
                fault: broken("the daemon cannot open another stream"),
            });
        }
        let (uploads, received) = mpsc::channel(WINDOW * 2);
        let window = Arc::new(Semaphore::new(WINDOW));
        let daemon = Arc::clone(self);
        let taken = Arc::clone(&window);
        let task = runtime.spawn(async move {
            let ended = match daemon.relay(opening, received, &taken).await {
                Ok(()) => FromDaemon::End { id },
                Err(fault) => FromDaemon::Failed { id, fault },
            };
            lock(&daemon.streams).remove(&id);
            // WHY: a host that no longer reads has ended, and its closed input ends this process.
            let _ = daemon.say(&ended);
        });
        streams.insert(
            id,
            Inbound {
                uploads,
                window,
                task: task.abort_handle(),
            },
        );
        Ok(())
    }

    /// Sends one request and carries its response back.
    async fn relay(
        self: &Arc<Self>,
        opening: Opening,
        mut received: mpsc::Receiver<Upload>,
        window: &Semaphore,
    ) -> Result<(), Fault> {
        let Opening {
            id,
            permit,
            head,
            content,
            ..
        } = opening;
        let mut request = head.request()?;
        let shape = &head.shape;
        let scope = EgressScope::of(shape.purpose, request.url()).ok_or(PermitRefusal::Scope)?;
        let sized = match content {
            Content::None => Some(0),
            Content::Sized(bytes) => Some(bytes),
            Content::Stream => None,
        };
        policy::check(
            Outgoing {
                purpose: shape.purpose,
                method: request.method(),
                url: request.url(),
                body_bytes: sized,
            },
            &[permit.scope().origin().to_owned()],
            shape.local_only,
        )
        .map_err(|denied| Fault::new(FaultKind::Request, denied.to_string()))?;
        let head_size = head_bytes(request.method(), request.url(), request.headers());
        self.charge(
            &permit,
            &scope,
            head_size.saturating_add(sized.unwrap_or(0)),
        )?;
        if let Some(name) = head.credential.as_ref().filter(|_| shape.speaks.is_none()) {
            let url = request.url().clone();
            self.vault
                .inject(name, shape.purpose, &url, request.headers_mut())?;
        }
        let shape = &Shape {
            fixed_origin: true,
            ..shape.clone()
        };
        if *request.method() == reqwest::Method::CONNECT {
            let stream: Box<dyn Duplex> = match shape.speaks {
                Some(protocol) => {
                    let sign_in = head
                        .credential
                        .as_deref()
                        .map(|name| self.vault.sign_in(name, request.url()))
                        .transpose()?;
                    stream::open(request.url(), protocol, sign_in).await?
                }
                None => Box::new(connect(request.url(), CONNECT_LIMIT).await?),
            };
            self.say(&FromDaemon::Answer(Box::new(Answer {
                id,
                status: reqwest::StatusCode::SWITCHING_PROTOCOLS.as_u16(),
                url: request.url().to_string(),
                headers: Fields::default(),
                length: None,
            })))?;
            return self
                .carry(id, stream, received, window, (permit, scope))
                .await;
        }
        let client = self.dialer.client(shape)?;
        if shape.upgrades {
            let response = client.execute(request).await?;
            return self
                .tunnel(id, response, received, window, (permit, scope))
                .await;
        }
        let refused = Arc::new(Mutex::new(None));
        match sized {
            Some(0) => {}
            Some(bytes) => {
                *request.body_mut() = Some(self.collect(id, bytes, &mut received).await?)
            }
            None => {
                *request.body_mut() = Some(reqwest::Body::wrap(Uploading {
                    daemon: Arc::clone(self),
                    id,
                    received: Mutex::new(received),
                    paid: (VecDeque::from([permit]), scope.clone()),
                    left: Rule::of(shape.purpose).max_body,
                    refused: Arc::clone(&refused),
                }));
            }
        }
        let sent = client.execute(request).await;
        if let Some(fault) = lock(&refused).take() {
            return Err(fault);
        }
        self.answer(id, sent?, window).await
    }

    fn charge(&self, permit: &EgressPermit, scope: &EgressScope, bytes: u64) -> Result<(), Fault> {
        let now = self.clock.now_ms();
        Ok(lock(&self.book).charge(permit, scope, bytes, now)?)
    }

    fn charge_all(
        &self,
        permits: &mut VecDeque<EgressPermit>,
        scope: &EgressScope,
        bytes: u64,
    ) -> Result<(), Fault> {
        let now = self.clock.now_ms();
        Ok(lock(&self.book).charge_all(permits, scope, bytes, now)?)
    }

    /// Waits for a whole request body, so that it can be sent again on a redirect.
    async fn collect(
        &self,
        id: u64,
        bytes: u64,
        received: &mut mpsc::Receiver<Upload>,
    ) -> Result<reqwest::Body, Fault> {
        let expected = usize::try_from(bytes).map_err(broken)?;
        let mut whole = Vec::with_capacity(expected.min(CHUNK_BYTES * WINDOW));
        loop {
            match received.recv().await {
                Some(Upload::Chunk(chunk)) => {
                    if whole.len() + chunk.len() > expected {
                        return Err(PermitRefusal::OverBytes.into());
                    }
                    whole.extend_from_slice(&chunk);
                    self.say(&FromDaemon::Took { id, chunks: 1 })?;
                }
                Some(Upload::End) if whole.len() == expected => return Ok(whole.into()),
                Some(Upload::Renewed(_)) => {}
                Some(Upload::End) | None => {
                    return Err(broken("the request ended before its content"));
                }
            }
        }
    }

    fn answer_head(&self, id: u64, response: &reqwest::Response) -> Result<(), Fault> {
        self.say(&FromDaemon::Answer(Box::new(Answer {
            id,
            status: response.status().as_u16(),
            url: response.url().to_string(),
            headers: Fields::of(response.headers()),
            length: response.content_length(),
        })))
    }

    async fn answer(
        &self,
        id: u64,
        mut response: reqwest::Response,
        window: &Semaphore,
    ) -> Result<(), Fault> {
        self.answer_head(id, &response)?;
        while let Some(chunk) = response.chunk().await? {
            for part in chunk.chunks(CHUNK_BYTES) {
                self.down(id, part, window).await?;
            }
        }
        Ok(())
    }

    async fn down(&self, id: u64, part: &[u8], window: &Semaphore) -> Result<(), Fault> {
        window.acquire().await.map_err(broken)?.forget();
        let len = part.len();
        self.write(&packet(&FromDaemon::Down { id, len }, part)?)
    }

    /// Carries bytes both ways after the server agreed to a two-way stream.
    async fn tunnel(
        &self,
        id: u64,
        response: reqwest::Response,
        received: mpsc::Receiver<Upload>,
        window: &Semaphore,
        paid: (EgressPermit, EgressScope),
    ) -> Result<(), Fault> {
        if response.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
            return self.answer(id, response, window).await;
        }
        self.answer_head(id, &response)?;
        let stream = response.upgrade().await?;
        self.carry(id, stream, received, window, paid).await
    }

    async fn carry(
        &self,
        id: u64,
        stream: impl AsyncRead + AsyncWrite,
        mut received: mpsc::Receiver<Upload>,
        window: &Semaphore,
        paid: (EgressPermit, EgressScope),
    ) -> Result<(), Fault> {
        let (mut from_server, mut to_server) = tokio::io::split(stream);
        let (permit, scope) = paid;
        let mut permits = VecDeque::from([permit]);
        let up = async {
            loop {
                match received.recv().await {
                    Some(Upload::Chunk(chunk)) => {
                        self.charge_all(&mut permits, &scope, chunk.len() as u64)?;
                        to_server
                            .write_all(&chunk)
                            .await
                            .map_err(|error| cut(&error))?;
                        to_server.flush().await.map_err(|error| cut(&error))?;
                        self.say(&FromDaemon::Took { id, chunks: 1 })?;
                    }
                    Some(Upload::Renewed(later)) => {
                        PermitBook::renew(&mut permits, later, self.clock.now_ms())
                    }
                    Some(Upload::End) | None => {
                        return to_server.shutdown().await.map_err(|error| cut(&error));
                    }
                }
            }
        };
        let down = async {
            let mut buffer = vec![0u8; CHUNK_BYTES];
            loop {
                let read = from_server
                    .read(&mut buffer)
                    .await
                    .map_err(|error| cut(&error))?;
                if read == 0 {
                    return Ok::<(), Fault>(());
                }
                self.down(id, &buffer[..read], window).await?;
            }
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

fn cut(error: &io::Error) -> Fault {
    Fault::new(FaultKind::Body, error.to_string())
}

/// A request body of unknown length, paid for as it arrives.
struct Uploading {
    daemon: Arc<Daemon>,
    id: u64,
    received: Mutex<mpsc::Receiver<Upload>>,
    paid: (VecDeque<EgressPermit>, EgressScope),
    left: u64,
    refused: Arc<Mutex<Option<Fault>>>,
}

impl Uploading {
    fn accept(&mut self, chunk: Bytes) -> Result<Frame<Bytes>, Fault> {
        let bytes = chunk.len() as u64;
        self.left = self
            .left
            .checked_sub(bytes)
            .ok_or(PermitRefusal::OverBytes)?;
        self.daemon
            .charge_all(&mut self.paid.0, &self.paid.1, bytes)?;
        self.daemon.say(&FromDaemon::Took {
            id: self.id,
            chunks: 1,
        })?;
        Ok(Frame::data(chunk))
    }
}

impl Body for Uploading {
    type Data = Bytes;
    type Error = Fault;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Fault>>> {
        let this = self.get_mut();
        loop {
            let next = lock(&this.received).poll_recv(context);
            let accepted = match next {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Upload::Chunk(chunk))) => this.accept(chunk),
                Poll::Ready(Some(Upload::Renewed(later))) => {
                    PermitBook::renew(&mut this.paid.0, later, this.daemon.clock.now_ms());
                    continue;
                }
                Poll::Ready(Some(Upload::End)) => return Poll::Ready(None),
                Poll::Ready(None) => Err(broken("the request ended before its content")),
            };
            if let Err(fault) = &accepted {
                *lock(&this.refused) = Some(fault.clone());
            }
            return Poll::Ready(Some(accepted));
        }
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::default()
    }
}
