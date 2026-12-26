//! The host's side: starts the daemon on demand, sends requests through it and
//! ends it when permits are revoked.

use std::fmt;
use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use lattice_base::runtime::lock;
use lattice_sys::backoff::Restarts;
use reqwest::{Response, ResponseBuilderExt, Url};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinSet;

use super::pin::ProgramPin;
use super::session::{send, unavailable, Part, Session, Shared, Ticket};
use super::wire::{broken, Answer, Content, Head, Opening, ToDaemon, CHUNK_BYTES};
use crate::credentials::Vault;
use crate::dial::Call;
use crate::fault::Fault;
use crate::permit::{EgressPermit, Lease, PermitDesk};

/// The daemon's file and the digest that it must have.
#[derive(Debug, Clone)]
pub struct EgressdProgram {
    pub path: PathBuf,
    pub pin: ProgramPin,
}

/// How the daemon ended when permits were revoked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// No daemon was running, so nothing could be sent.
    Idle,
    /// The daemon closed its connections and confirmed it in time.
    Confirmed,
    /// The daemon did not confirm in time and was killed.
    Killed,
}

/// What a revocation did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Revocation {
    pub ended: Ended,
    /// Requests and streams that were cut off.
    pub closed: usize,
    /// Time until the last connection was closed.
    pub elapsed: Duration,
    /// Whether no process is left that holds a connection.
    pub gone: bool,
}

/// Sends requests through `lattice-egressd`.
pub struct Egressd {
    program: EgressdProgram,
    desk: Arc<PermitDesk>,
    vault: Arc<Vault>,
    session: Mutex<Option<Arc<Session>>>,
    starting: tokio::sync::Mutex<Restarts>,
    stuck: AtomicBool,
}

impl fmt::Debug for Egressd {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Egressd")
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl Egressd {
    pub fn new(program: EgressdProgram, desk: Arc<PermitDesk>, vault: Arc<Vault>) -> Self {
        Self {
            program,
            desk,
            vault,
            session: Mutex::default(),
            starting: tokio::sync::Mutex::default(),
            stuck: AtomicBool::new(false),
        }
    }

    /// Sends one request on a permit whose lease the caller holds.
    pub async fn send(
        &self,
        call: Call,
        permit: &EgressPermit,
        lease: &Lease,
    ) -> Result<Response, Fault> {
        let (answer, body) = self.exchange(call, permit, lease).await?.into_parts();
        response(&answer, reqwest::Body::wrap(body))
    }

    /// Opens a two-way stream, or returns the response of a server that refused.
    pub async fn tunnel(
        &self,
        call: Call,
        permit: &EgressPermit,
        lease: &Lease,
    ) -> Result<(Response, Option<Tunnel>), Fault> {
        let exchange = self.exchange(call.upgrading(), permit, lease).await?;
        let queue = exchange.queue.clone();
        let window = Arc::clone(&exchange.window);
        let (answer, body) = exchange.into_parts();
        if answer.status != reqwest::StatusCode::SWITCHING_PROTOCOLS.as_u16() {
            return Ok((response(&answer, reqwest::Body::wrap(body))?, None));
        }
        let head = response(&answer, reqwest::Body::default())?;
        Ok((head, Some(Tunnel::new(body, queue, window, &self.desk))))
    }

    async fn exchange(
        &self,
        mut call: Call,
        permit: &EgressPermit,
        lease: &Lease,
    ) -> Result<Exchange, Fault> {
        tokio::select! {
            biased;
            () = lease.revoked() => Err(Fault::revoked()),
            answered = async {
                let session = self.running(permit, lease).await?;
                if let Some(name) = &call.credential {
                    session.provide(&self.vault, name).await?;
                }
                let body = call.request.body_mut().take();
                let content = match &body {
                    None => Content::None,
                    Some(body) => body
                        .as_bytes()
                        .map_or(Content::Stream, |bytes| Content::Sized(bytes.len() as u64)),
                };
                let Ticket { id, mut answer, parts, window } = session.ticket()?;
                let guard = Incoming {
                    id,
                    parts,
                    left: None,
                    ended: false,
                    shared: Arc::clone(&session.shared),
                };
                let opening = Opening {
                    id,
                    clock_ms: self.desk.now_ms(),
                    permit: permit.clone(),
                    head: Head::of(&call.shape, &call.request, call.credential.as_deref()),
                    content,
                };
                session.say(&ToDaemon::Open(Box::new(opening)), &[]).await?;
                let queue = session.sender();
                let uploaded = async {
                    if let Some(body) = body {
                        upload(id, body, &queue, &window).await?;
                    }
                    std::future::pending::<Result<Answer, Fault>>().await
                };
                let answer = tokio::select! {
                    biased;
                    answer = &mut answer => answer
                        .unwrap_or_else(|_| Err(unavailable("lattice-egressd has ended")))?,
                    // WHY: a refusal ends the upload too, and says why where the upload cannot.
                    failed = uploaded => answer.try_recv().unwrap_or(failed)?,
                };
                Ok(Exchange { queue, answer, body: guard, window })
            } => answered,
        }
    }

    /// The daemon of the permit's generation, started if none runs.
    async fn running(&self, permit: &EgressPermit, lease: &Lease) -> Result<Arc<Session>, Fault> {
        let mut restarts = self.starting.lock().await;
        let current = lock(&self.session).clone();
        if let Some(session) = current {
            if session.is_alive() && session.generation == permit.generation() {
                return Ok(session);
            }
            let crashed = !session.is_alive();
            self.close(&session, Instant::now()).await;
            if crashed {
                restarts.ended(Instant::now());
            }
        }
        if self.stuck.load(Ordering::Acquire) {
            return Err(unavailable("an earlier lattice-egressd could not be ended"));
        }
        if restarts.wait(Instant::now()).is_some() {
            return Err(unavailable("lattice-egressd waits before it starts again"));
        }
        restarts.started(Instant::now());
        let started = Session::start(&self.program, self.desk.terms()).await;
        let session = match started {
            Ok(session) => Arc::new(session),
            Err(fault) => {
                restarts.ended(Instant::now());
                return Err(fault);
            }
        };
        *lock(&self.session) = Some(Arc::clone(&session));
        if !lease.is_open() || session.generation != permit.generation() {
            self.close(&session, Instant::now()).await;
            return Err(Fault::revoked());
        }
        Ok(session)
    }

    async fn close(&self, session: &Arc<Session>, began: Instant) -> Revocation {
        {
            let mut current = lock(&self.session);
            if current
                .as_ref()
                .is_some_and(|now| Arc::ptr_eq(now, session))
            {
                *current = None;
            }
        }
        let closing = session.end(began).await;
        if !closing.gone {
            self.stuck.store(true, Ordering::Release);
        }
        Revocation {
            ended: if closing.acknowledged {
                Ended::Confirmed
            } else {
                Ended::Killed
            },
            closed: closing.closed,
            elapsed: began.elapsed(),
            gone: closing.gone,
        }
    }

    /// Closes every connection. Call it after [`PermitDesk::apply`], so that no
    /// request can start again on a permit that was revoked.
    pub async fn revoke(&self) -> Revocation {
        let began = Instant::now();
        let current = lock(&self.session).clone();
        match current {
            Some(session) => self.close(&session, began).await,
            None => Revocation {
                ended: Ended::Idle,
                closed: 0,
                elapsed: began.elapsed(),
                gone: !self.stuck.load(Ordering::Acquire),
            },
        }
    }

    /// The process id of the daemon while one runs.
    pub async fn pid(&self) -> Option<u32> {
        let session = lock(&self.session).clone()?;
        session.pid().await
    }
}

struct Exchange {
    queue: mpsc::Sender<Vec<u8>>,
    answer: Answer,
    body: Incoming,
    window: Arc<Semaphore>,
}

impl Exchange {
    fn into_parts(self) -> (Answer, Incoming) {
        let mut body = self.body;
        body.left = self.answer.length;
        (self.answer, body)
    }
}

fn response(answer: &Answer, body: reqwest::Body) -> Result<Response, Fault> {
    let invalid = || broken("the response head is not valid");
    let url = Url::parse(&answer.url).map_err(|_| invalid())?;
    let mut response = http::Response::builder()
        .status(answer.status)
        .url(url)
        .body(body)
        .map_err(|_| invalid())?;
    *response.headers_mut() = answer.headers.map().ok_or_else(invalid)?;
    Ok(response.into())
}

/// Sends a request body in chunks, no faster than the daemon takes them.
async fn upload(
    id: u64,
    mut body: reqwest::Body,
    queue: &mpsc::Sender<Vec<u8>>,
    window: &Semaphore,
) -> Result<(), Fault> {
    loop {
        let next = std::future::poll_fn(|context| Pin::new(&mut body).poll_frame(context)).await;
        let Some(frame) = next else {
            return send(queue, &ToDaemon::UpEnd { id }, &[]).await;
        };
        if let Ok(data) = frame?.into_data() {
            for chunk in data.chunks(CHUNK_BYTES) {
                up(id, chunk, queue, window).await?;
            }
        }
    }
}

async fn up(
    id: u64,
    chunk: &[u8],
    queue: &mpsc::Sender<Vec<u8>>,
    window: &Semaphore,
) -> Result<(), Fault> {
    let ended = |_| unavailable("lattice-egressd has ended");
    window.acquire().await.map_err(ended)?.forget();
    let len = chunk.len();
    send(queue, &ToDaemon::Up { id, len }, chunk).await
}

/// The content of a response. Dropping it closes the connection.
struct Incoming {
    id: u64,
    parts: mpsc::Receiver<Part>,
    left: Option<u64>,
    ended: bool,
    shared: Arc<Shared>,
}

impl Incoming {
    fn poll_part(&mut self, context: &mut Context<'_>) -> Poll<Option<Result<Bytes, Fault>>> {
        if self.ended {
            return Poll::Ready(None);
        }
        let part = match self.parts.poll_recv(context) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(part) => part,
        };
        Poll::Ready(match part {
            Some(Part::Chunk(chunk)) => {
                self.shared.took(self.id);
                self.left = self
                    .left
                    .map(|left| left.saturating_sub(chunk.len() as u64));
                Some(Ok(chunk))
            }
            Some(Part::End) => {
                self.ended = true;
                None
            }
            Some(Part::Failed(fault)) => {
                self.ended = true;
                Some(Err(fault))
            }
            None => {
                self.ended = true;
                Some(Err(unavailable("lattice-egressd has ended")))
            }
        })
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        self.shared.close(self.id);
    }
}

impl Body for Incoming {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        self.get_mut()
            .poll_part(context)
            .map(|part| part.map(|chunk| chunk.map(Frame::data).map_err(io::Error::from)))
    }

    fn is_end_stream(&self) -> bool {
        self.ended
    }

    fn size_hint(&self) -> SizeHint {
        self.left
            .map_or_else(SizeHint::default, SizeHint::with_exact)
    }
}

/// Lets a two-way stream go on with later permits.
#[derive(Debug, Clone)]
pub struct Renewer {
    id: u64,
    queue: mpsc::Sender<Vec<u8>>,
    desk: Arc<PermitDesk>,
}

impl Renewer {
    /// Adds a permit that is used after the earlier ones are spent or ended.
    pub async fn renew(&self, permit: &EgressPermit) -> Result<(), Fault> {
        let frame = ToDaemon::Renew {
            id: self.id,
            clock_ms: self.desk.now_ms(),
            permit: permit.clone(),
        };
        send(&self.queue, &frame, &[]).await
    }
}

/// A two-way stream through the daemon.
pub struct Tunnel {
    near: DuplexStream,
    renewer: Renewer,
    failed: Arc<Mutex<Option<Fault>>>,
    _pumps: JoinSet<()>,
}

impl Tunnel {
    fn new(
        mut incoming: Incoming,
        queue: mpsc::Sender<Vec<u8>>,
        window: Arc<Semaphore>,
        desk: &Arc<PermitDesk>,
    ) -> Self {
        let id = incoming.id;
        let (near, far) = tokio::io::duplex(CHUNK_BYTES);
        let (mut outgoing, mut arriving) = tokio::io::split(far);
        let failed = Arc::new(Mutex::new(None));
        let mut pumps = JoinSet::new();
        let up_queue = queue.clone();
        pumps.spawn(async move {
            let mut buffer = vec![0u8; CHUNK_BYTES];
            while let Ok(read) = outgoing.read(&mut buffer).await {
                if read == 0 {
                    let _ = send(&up_queue, &ToDaemon::UpEnd { id }, &[]).await;
                    return;
                }
                if up(id, &buffer[..read], &up_queue, &window).await.is_err() {
                    return;
                }
            }
        });
        let fault = Arc::clone(&failed);
        pumps.spawn(async move {
            loop {
                let next = std::future::poll_fn(|context| incoming.poll_part(context)).await;
                match next {
                    Some(Ok(chunk)) => {
                        if arriving.write_all(&chunk).await.is_err() {
                            return;
                        }
                    }
                    Some(Err(reason)) => {
                        *lock(&fault) = Some(reason);
                        break;
                    }
                    None => break,
                }
            }
            let _ = arriving.shutdown().await;
        });
        Self {
            near,
            renewer: Renewer {
                id,
                queue,
                desk: Arc::clone(desk),
            },
            failed,
            _pumps: pumps,
        }
    }

    pub fn renewer(&self) -> Renewer {
        self.renewer.clone()
    }

    fn fault(&self) -> Option<io::Error> {
        lock(&self.failed).clone().map(io::Error::from)
    }
}

impl AsyncRead for Tunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let read = Pin::new(&mut self.near).poll_read(context, buffer);
        if matches!(read, Poll::Ready(Ok(()))) && buffer.filled().len() == before {
            if let Some(error) = self.fault() {
                return Poll::Ready(Err(error));
            }
        }
        read
    }
}

impl AsyncWrite for Tunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        if let Some(error) = self.fault() {
            return Poll::Ready(Err(error));
        }
        Pin::new(&mut self.near).poll_write(context, buffer)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.near).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.near).poll_shutdown(context)
    }
}
