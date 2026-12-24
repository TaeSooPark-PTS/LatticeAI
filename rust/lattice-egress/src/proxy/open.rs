//! The connections that are open, so that a revocation can close them.

use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use lattice_base::runtime::lock;
use reqwest::{Response, ResponseBuilderExt};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::fault::Fault;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Data that was sent, or was being sent, when its permit was withdrawn. It
/// cannot be called back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disclosure {
    pub purpose: &'static str,
    pub origin: String,
    pub permit: u64,
    /// The most bytes that the server can have received.
    pub bytes: u64,
}

pub(super) trait Cut: Send + Sync {
    fn cut(&self);
}

struct Entry {
    disclosure: Disclosure,
    stream: Option<Arc<dyn Cut>>,
}

#[derive(Default)]
pub(super) struct Registry {
    entries: Mutex<(u64, HashMap<u64, Entry>)>,
}

impl Registry {
    pub(super) fn enter(self: &Arc<Self>, disclosure: Disclosure) -> Held {
        let mut entries = lock(&self.entries);
        entries.0 += 1;
        let id = entries.0;
        entries.1.insert(
            id,
            Entry {
                disclosure,
                stream: None,
            },
        );
        Held {
            registry: Arc::clone(self),
            id,
        }
    }

    /// Closes everything that is open and tells what had been sent on it.
    pub(super) fn cut_all(&self) -> Vec<Disclosure> {
        let entries: Vec<(u64, Entry)> = lock(&self.entries).1.drain().collect();
        let mut disclosed: Vec<(u64, Disclosure)> = entries
            .into_iter()
            .map(|(id, entry)| {
                if let Some(stream) = entry.stream {
                    stream.cut();
                }
                (id, entry.disclosure)
            })
            .collect();
        disclosed.sort_by_key(|(id, _)| *id);
        disclosed.into_iter().map(|(_, entry)| entry).collect()
    }
}

/// Keeps one request in the registry until it is over.
pub(super) struct Held {
    registry: Arc<Registry>,
    id: u64,
}

impl Held {
    /// Puts a stream under the registry, or cuts it if it was already closed.
    pub(super) fn guard(&self, stream: Arc<dyn Cut>) {
        let mut entries = lock(&self.registry.entries);
        if let Some(entry) = entries.1.get_mut(&self.id) {
            entry.stream = Some(stream);
        } else {
            drop(entries);
            stream.cut();
        }
    }

    pub(super) fn add_bytes(&self, bytes: u64) {
        if let Some(entry) = lock(&self.registry.entries).1.get_mut(&self.id) {
            entry.disclosure.bytes = entry.disclosure.bytes.saturating_add(bytes);
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        lock(&self.registry.entries).1.remove(&self.id);
    }
}

struct Inner<T> {
    stream: Option<T>,
    wakers: [Option<Waker>; 2],
}

/// A stream that can be closed from outside while someone waits on it.
struct Slot<T>(Mutex<Inner<T>>);

const READER: usize = 0;
const WRITER: usize = 1;

impl<T> Slot<T> {
    fn new(stream: T) -> Self {
        Self(Mutex::new(Inner {
            stream: Some(stream),
            wakers: [None, None],
        }))
    }

    /// Polls the stream, or tells that it was cut.
    fn poll<R>(
        &self,
        side: usize,
        context: &mut Context<'_>,
        poll: impl FnOnce(&mut T, &mut Context<'_>) -> Poll<R>,
    ) -> Poll<Option<R>> {
        let mut inner = lock(&self.0);
        let Some(stream) = inner.stream.as_mut() else {
            return Poll::Ready(None);
        };
        let polled = poll(stream, context).map(Some);
        if polled.is_pending() {
            inner.wakers[side] = Some(context.waker().clone());
        }
        polled
    }
}

impl<T: Send> Cut for Slot<T> {
    fn cut(&self) {
        let (stream, wakers) = {
            let mut inner = lock(&self.0);
            (inner.stream.take(), std::mem::take(&mut inner.wakers))
        };
        drop(stream);
        wakers.into_iter().flatten().for_each(Waker::wake);
    }
}

/// The body of a response, under the registry until it was read or dropped.
struct GuardedBody {
    slot: Arc<Slot<reqwest::Body>>,
    held: Option<Held>,
}

impl Body for GuardedBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.get_mut();
        if this.held.is_none() {
            return Poll::Ready(None);
        }
        let polled = this.slot.poll(READER, context, |body, context| {
            Pin::new(body).poll_frame(context)
        });
        let Poll::Ready(frame) = polled else {
            return Poll::Pending;
        };
        let frame = match frame {
            Some(Some(Ok(frame))) => return Poll::Ready(Some(Ok(frame))),
            Some(None) => None,
            Some(Some(Err(error))) => Some(Err(error.into())),
            None => Some(Err(Fault::revoked().into())),
        };
        this.held = None;
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.held.is_none()
            || lock(&self.slot.0)
                .stream
                .as_ref()
                .is_some_and(Body::is_end_stream)
    }

    fn size_hint(&self) -> SizeHint {
        lock(&self.slot.0)
            .stream
            .as_ref()
            .map_or_else(SizeHint::default, Body::size_hint)
    }
}

/// The same response, whose body ends when permits are withdrawn.
pub(super) fn guarded(response: Response, held: Held) -> Result<Response, Fault> {
    let url = response.url().clone();
    let (parts, body) = http::Response::from(response).into_parts();
    let slot = Arc::new(Slot::new(body));
    held.guard(Arc::<Slot<reqwest::Body>>::clone(&slot));
    let body = reqwest::Body::wrap(GuardedBody {
        slot,
        held: Some(held),
    });
    let mut whole = http::Response::builder()
        .url(url)
        .body(body)
        .map_err(crate::egressd::broken)?;
    *whole.status_mut() = parts.status;
    *whole.version_mut() = parts.version;
    *whole.headers_mut() = parts.headers;
    whole.extensions_mut().extend(parts.extensions);
    Ok(whole.into())
}

pub(super) trait TwoWay: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> TwoWay for T {}

/// A two-way stream that ends when permits are withdrawn.
pub(super) struct GuardedStream {
    slot: Arc<Slot<Box<dyn TwoWay>>>,
    held: Held,
}

impl GuardedStream {
    pub(super) fn new(stream: impl TwoWay + 'static, held: Held) -> Self {
        let slot = Arc::new(Slot::new(Box::new(stream) as Box<dyn TwoWay>));
        held.guard(Arc::<Slot<Box<dyn TwoWay>>>::clone(&slot));
        Self { slot, held }
    }

    pub(super) fn held(&self) -> &Held {
        &self.held
    }

    fn poll<R>(
        &self,
        side: usize,
        context: &mut Context<'_>,
        poll: impl FnOnce(Pin<&mut Box<dyn TwoWay>>, &mut Context<'_>) -> Poll<io::Result<R>>,
    ) -> Poll<io::Result<R>> {
        self.slot
            .poll(side, context, |stream, context| {
                poll(Pin::new(stream), context)
            })
            .map(|polled| {
                polled.unwrap_or_else(|| {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        Fault::revoked(),
                    ))
                })
            })
    }
}

impl AsyncRead for GuardedStream {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll(READER, context, |stream, context| {
            stream.poll_read(context, buffer)
        })
    }
}

impl AsyncWrite for GuardedStream {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.poll(WRITER, context, |stream, context| {
            stream.poll_write(context, buffer)
        })
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll(WRITER, context, |stream, context| {
            stream.poll_flush(context)
        })
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll(WRITER, context, |stream, context| {
            stream.poll_shutdown(context)
        })
    }
}
