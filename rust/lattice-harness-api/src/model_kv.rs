use crate::model::{GenerationRequest, GenerationResponse, ModelBackend};
use crate::{BoxFuture, HarnessError, HarnessResult};
use std::path::PathBuf;
use std::sync::Arc;

/// A backend bound to a single loaded model and its sequence namespace.
pub trait KvBackend: Send + Sync {
    fn supports_fork(&self) -> bool {
        true
    }
    fn supports_rewind(&self) -> bool {
        true
    }
    fn create<'a>(
        &'a self,
        request: &'a GenerationRequest,
    ) -> BoxFuture<'a, HarnessResult<Box<dyn KvSequence>>>;
    fn restore(&self, path: PathBuf) -> BoxFuture<'_, HarnessResult<Box<dyn KvSequence>>>;
}

/// A private sequence. Dropping the handle must release its backend slot even on cancellation.
pub trait KvSequence: Send + Sync {
    fn prompt_len(&self) -> usize;
    fn fork(&self) -> BoxFuture<'_, HarnessResult<Box<dyn KvSequence>>>;
    fn rewind(&mut self, new_len: usize) -> BoxFuture<'_, HarnessResult<()>>;
    fn save(&self, path: PathBuf) -> BoxFuture<'_, HarnessResult<String>>;
    fn generate(
        &mut self,
        request: GenerationRequest,
    ) -> BoxFuture<'_, HarnessResult<GenerationResponse>>;
    fn delete(self: Box<Self>) {
        drop(self)
    }
}

struct BoundSequence {
    owner: Arc<dyn KvBackend>,
    base: GenerationRequest,
    sequence: Box<dyn KvSequence>,
}

impl BoundSequence {
    fn matches(&self, owner: &Arc<dyn KvBackend>, req: &GenerationRequest) -> bool {
        Arc::ptr_eq(&self.owner, owner)
            && self.base.model == req.model
            && self.base.messages == req.messages
            && self.base.tools == req.tools
            && self.base.prefill == req.prefill
            && self.base.cache_key == req.cache_key
    }
}

#[derive(Default)]
pub struct SharedPrompt {
    root: Option<BoundSequence>,
}

impl SharedPrompt {
    async fn candidate(
        &mut self,
        backend: Arc<dyn KvBackend>,
        req: &GenerationRequest,
    ) -> HarnessResult<Box<dyn KvSequence>> {
        if let Some(root) = &self.root {
            if root.matches(&backend, req) {
                return root.sequence.fork().await;
            }
        }
        self.root = None;
        let root = backend.create(req).await?;
        let child = root.fork().await?;
        self.root = Some(BoundSequence {
            owner: backend,
            base: req.clone(),
            sequence: root,
        });
        Ok(child)
    }
}

/// One generation and its optional repetition retry, scoped to one request.
pub struct KvAttempt<'a> {
    shared: Option<&'a mut SharedPrompt>,
    active: Option<BoundSequence>,
}

impl<'a> KvAttempt<'a> {
    pub fn new(shared: Option<&'a mut SharedPrompt>) -> Self {
        Self {
            shared,
            active: None,
        }
    }

    pub async fn decode<B: ModelBackend + ?Sized>(
        &mut self,
        backend: &B,
        req: GenerationRequest,
    ) -> HarnessResult<GenerationResponse> {
        let Some(kv) = backend.kv_backend(&req.model) else {
            return backend.generate(req, None).await;
        };
        if let Some(mut active) = self.active.take() {
            if kv.supports_rewind() && active.matches(&kv, &req) {
                let len = active.sequence.prompt_len();
                match active.sequence.rewind(len).await {
                    Ok(()) => return active.sequence.generate(req).await,
                    Err(HarnessError::Unsupported { .. }) => {}
                    Err(err) => return Err(err),
                }
            }
            drop(active);
            return backend.generate(req, None).await;
        }
        let mut sequence = match self.shared.as_mut() {
            Some(shared) if kv.supports_fork() => match shared.candidate(kv.clone(), &req).await {
                Ok(child) => child,
                Err(HarnessError::Unsupported { .. }) => {
                    shared.root = None;
                    return backend.generate(req, None).await;
                }
                Err(err) => return Err(err),
            },
            _ if kv.supports_rewind() => kv.create(&req).await?,
            _ => return backend.generate(req, None).await,
        };
        if !kv.supports_rewind() {
            return sequence.generate(req).await;
        }
        let base = req.clone();
        let response = sequence.generate(req).await?;
        self.active = Some(BoundSequence {
            owner: kv,
            base,
            sequence,
        });
        Ok(response)
    }
}
