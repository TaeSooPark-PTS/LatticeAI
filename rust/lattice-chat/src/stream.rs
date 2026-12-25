use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use bytes::Bytes;
use futures_core::Stream;
use lattice_base::resource::tenants;
use serde_json::json;

use crate::publication::{PublicationPermit, Revoked};

pub const FRAME_BUFFER: usize = 32;

/// How long a reader may take nothing while tenants share the models of this machine.
const MOST_STALL: std::time::Duration = std::time::Duration::from_secs(60);

/// Shown in place of text that may no longer be published.
pub const REVOKED_NOTICE: &str = "[접근 권한이 변경되어 나머지 답변을 표시하지 않았습니다. / Access changed, so the rest of this answer was withheld.]";

#[derive(Debug)]
enum Frame {
    Open(Bytes),
    Gated(Bytes, Arc<PublicationPermit>),
    Revoked(Revoked),
}

fn revocation_frame(reason: Revoked) -> Bytes {
    Bytes::from(crate::sse::data_frame(&json!({
        "chunk": format!("\n\n{REVOKED_NOTICE}"),
        "revoked": true,
        "reason": reason.as_str(),
        "error": REVOKED_NOTICE,
    })))
}

#[derive(Debug, Clone)]
pub struct FrameSink {
    inner: tokio::sync::mpsc::Sender<Frame>,
}

impl FrameSink {
    async fn queue(&self, frame: Frame) -> bool {
        let sent = self.inner.send(frame);
        if !tenants::is_enforced() {
            return sent.await.is_ok();
        }
        // WHY: the answer holds its tenant's turn, so a reader that stops reading would keep it.
        matches!(tokio::time::timeout(MOST_STALL, sent).await, Ok(Ok(())))
    }

    pub async fn send(&self, frame: impl Into<Bytes>) -> bool {
        self.queue(Frame::Open(frame.into())).await
    }

    /// Queues a frame that is dropped if its permit is revoked before the reader takes it.
    pub async fn send_gated(
        &self,
        frame: impl Into<Bytes>,
        permit: &Arc<PublicationPermit>,
    ) -> bool {
        self.queue(Frame::Gated(frame.into(), Arc::clone(permit)))
            .await
    }

    /// Tells the reader that publication stopped. The reader sees this at most once.
    pub async fn send_revoked(&self, reason: Revoked) -> bool {
        self.queue(Frame::Revoked(reason)).await
    }

    pub fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }

    pub async fn closed(&self) {
        self.inner.closed().await;
    }

    pub async fn done(&self) -> bool {
        self.send(crate::sse::DONE).await
    }
}

#[derive(Debug)]
pub struct FrameStream {
    inner: tokio::sync::mpsc::Receiver<Frame>,
    revoked: bool,
    heartbeat: tokio::time::Interval,
}

impl Stream for FrameStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            let reason = match self.inner.poll_recv(context) {
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some(Frame::Open(bytes))) => return Poll::Ready(Some(Ok(bytes))),
                Poll::Ready(Some(Frame::Gated(bytes, permit))) => match permit.enter() {
                    Ok(_guard) if !self.revoked => return Poll::Ready(Some(Ok(bytes))),
                    Ok(_) => continue,
                    Err(reason) => reason,
                },
                Poll::Ready(Some(Frame::Revoked(reason))) => reason,
                Poll::Pending => {
                    return self
                        .heartbeat
                        .poll_tick(context)
                        .map(|_| Some(Ok(Bytes::from_static(b": keepalive\n\n"))))
                }
            };
            if !std::mem::replace(&mut self.revoked, true) {
                return Poll::Ready(Some(Ok(revocation_frame(reason))));
            }
        }
    }
}

pub fn frame_channel() -> (FrameSink, FrameStream) {
    let (sender, receiver) = tokio::sync::mpsc::channel(FRAME_BUFFER);
    let period = std::time::Duration::from_secs(15);
    let mut heartbeat = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    (
        FrameSink { inner: sender },
        FrameStream {
            inner: receiver,
            revoked: false,
            heartbeat,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn frames_arrive_in_order_and_the_stream_ends_with_the_sender() {
        let (sink, stream) = frame_channel();
        let writer = tokio::spawn(async move {
            assert!(sink.send("data: a\n\n").await);
            assert!(sink.done().await);
        });
        let body = axum::body::Body::from_stream(stream);
        let bytes = axum::body::to_bytes(body, 4096).await.unwrap();
        writer.await.unwrap();
        assert_eq!(
            String::from_utf8(bytes.to_vec()).unwrap(),
            "data: a\n\ndata: [DONE]\n\n"
        );
    }

    #[tokio::test]
    async fn frames_already_queued_are_dropped_once_their_permit_is_revoked() {
        let gate = crate::publication::PublicationGate::default();
        let permit = Arc::new(gate.permit(&["w".to_string()]).unwrap());
        let (sink, stream) = frame_channel();
        assert!(sink.send_gated("data: secret-1\n\n", &permit).await);
        assert!(sink.send_gated("data: secret-2\n\n", &permit).await);
        assert!(sink.send_revoked(Revoked::Scope).await);
        assert!(sink.done().await);
        drop(sink);
        assert!(gate.revoke("w").drained);
        let body = axum::body::Body::from_stream(stream);
        let bytes = axum::body::to_bytes(body, 4096).await.unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(!text.contains("secret"), "{text}");
        assert_eq!(text.matches("scope_revoked").count(), 1, "{text}");
        assert!(text.ends_with(crate::sse::DONE));
    }

    #[tokio::test]
    async fn a_dropped_reader_tells_the_producer_to_stop() {
        let (sink, stream) = frame_channel();
        drop(stream);
        assert!(!sink.send("data: x\n\n").await);
        assert!(!sink.done().await);
        assert!(format!("{sink:?}").contains("FrameSink"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_reader_that_stops_reading_gives_up_the_turn_of_its_tenant() {
        let (sink, _stream) = frame_channel();
        for _ in 0..FRAME_BUFFER {
            assert!(sink.send("data: x\n\n").await);
        }
        let quotas = [("red".to_string(), tenants::Quota::default())];
        tenants::enforce(quotas.into());
        let stalled = tokio::time::Instant::now();
        assert!(!sink.send("data: x\n\n").await);
        assert!(stalled.elapsed() >= MOST_STALL);
        tenants::enforce(Default::default());
    }
}
