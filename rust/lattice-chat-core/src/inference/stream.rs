use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lattice_harness_api::exec::{CancelHandle, ExecContext, InferencePort, InferenceRequest};
use lattice_harness_api::model::{GenerationResponse, TokenSink};
use lattice_harness_api::{HarnessError, HarnessResult};
use tokio::sync::Notify;

type InferFuture = Pin<Box<dyn Future<Output = HarnessResult<GenerationResponse>> + Send>>;

#[derive(Default)]
pub(super) struct StreamSignal {
    connected: AtomicBool,
    notify: Notify,
}

impl StreamSignal {
    pub(super) fn connect(&self) {
        self.connected.store(true, Ordering::Release);
        self.notify.notify_one();
    }

    fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }
}

#[derive(Default)]
struct Pieces {
    queue: Mutex<VecDeque<String>>,
    notify: Notify,
    stopped: AtomicBool,
}

impl Pieces {
    fn pop(&self) -> Option<String> {
        self.queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .pop_front()
    }
}

struct QueueSink {
    pieces: Arc<Pieces>,
}

impl TokenSink for QueueSink {
    fn on_text(&self, delta: &str) {
        self.pieces
            .queue
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push_back(delta.to_owned());
        self.pieces.notify.notify_one();
    }

    fn should_continue(&self) -> bool {
        !self.pieces.stopped.load(Ordering::Acquire)
    }
}

pub(super) fn error_detail(error: HarnessError) -> String {
    match error {
        HarnessError::Backend { detail, .. } => detail,
        other => other.to_string(),
    }
}

pub struct GatewayStream {
    pieces: Arc<Pieces>,
    signal: Arc<StreamSignal>,
    cancel: CancelHandle,
    call: Option<InferFuture>,
    outcome: Option<Result<(), String>>,
}

impl std::fmt::Debug for GatewayStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GatewayStream")
            .field("running", &self.call.is_some())
            .finish_non_exhaustive()
    }
}

impl GatewayStream {
    pub(super) fn start(
        port: Arc<dyn InferencePort>,
        ctx: ExecContext,
        request: InferenceRequest,
        signal: Arc<StreamSignal>,
    ) -> Self {
        let pieces = Arc::new(Pieces::default());
        let sink: Arc<dyn TokenSink> = Arc::new(QueueSink {
            pieces: Arc::clone(&pieces),
        });
        let cancel = ctx.cancel_handle();
        let call: InferFuture =
            Box::pin(async move { port.infer(&ctx, request, Some(sink)).await });
        Self {
            pieces,
            signal,
            cancel,
            call: Some(call),
            outcome: None,
        }
    }

    fn settle(&mut self, result: HarnessResult<GenerationResponse>) {
        self.call = None;
        self.outcome = Some(result.map(|_| ()).map_err(error_detail));
    }

    pub(super) async fn connected(&mut self) -> Result<(), String> {
        loop {
            if self.signal.is_connected() {
                return Ok(());
            }
            let Some(call) = self.call.as_mut() else {
                return match self.outcome.take() {
                    Some(Err(error)) => Err(error),
                    settled => {
                        self.outcome = settled;
                        Ok(())
                    }
                };
            };
            let signal = Arc::clone(&self.signal);
            let finished = tokio::select! {
                biased;
                _ = signal.notify.notified() => None,
                result = call => Some(result),
            };
            if let Some(result) = finished {
                self.settle(result);
            }
        }
    }

    pub async fn next_text(&mut self) -> Result<Option<String>, String> {
        loop {
            if let Some(piece) = self.pieces.pop() {
                return Ok(Some(piece));
            }
            let Some(call) = self.call.as_mut() else {
                return match self.outcome.take() {
                    Some(Err(error)) => Err(error),
                    _ => Ok(None),
                };
            };
            let pieces = Arc::clone(&self.pieces);
            let finished = tokio::select! {
                biased;
                _ = pieces.notify.notified() => None,
                result = call => Some(result),
            };
            if let Some(result) = finished {
                self.settle(result);
            }
        }
    }

    pub async fn drain(
        mut self,
        on_piece: &mut (dyn FnMut(&str) -> bool + Send),
    ) -> Result<(), String> {
        while let Some(piece) = self.next_text().await? {
            if !on_piece(&piece) {
                break;
            }
        }
        Ok(())
    }
}

impl Drop for GatewayStream {
    fn drop(&mut self) {
        self.pieces.stopped.store(true, Ordering::Release);
        self.cancel.cancel();
    }
}
