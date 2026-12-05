use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

use crate::{HarnessError, HarnessResult};

static WAITER_IDS: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct CancelNode {
    flag: AtomicBool,
    waiters: Mutex<Vec<(u64, Waker)>>,
}

impl CancelNode {
    fn waiters(&self) -> MutexGuard<'_, Vec<(u64, Waker)>> {
        self.waiters
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[derive(Clone, Default)]
pub struct CancelHandle {
    node: Arc<CancelNode>,
    parent: Option<Box<CancelHandle>>,
}

impl CancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.node.flag.store(true, Ordering::SeqCst);
        let waiters = std::mem::take(&mut *self.node.waiters());
        for (_, waker) in waiters {
            waker.wake();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.chain()
            .any(|handle| handle.node.flag.load(Ordering::Acquire))
    }

    pub fn child(&self) -> Self {
        Self {
            node: Arc::default(),
            parent: Some(Box::new(self.clone())),
        }
    }

    pub fn cancelled(&self) -> Cancelled {
        Cancelled {
            handle: self.clone(),
            id: WAITER_IDS.fetch_add(1, Ordering::Relaxed),
            registered: None,
        }
    }

    pub fn scoped<F: Future>(&self, future: F) -> Scoped<F> {
        Scoped {
            future: Box::pin(future),
            cancelled: self.cancelled(),
        }
    }

    pub fn waiting(&self) -> usize {
        self.node.waiters().len()
    }

    fn chain(&self) -> impl Iterator<Item = &CancelHandle> {
        std::iter::successors(Some(self), |handle| handle.parent.as_deref())
    }

    fn register(&self, id: u64, waker: &Waker) {
        for handle in self.chain() {
            let mut waiters = handle.node.waiters();
            match waiters.iter_mut().find(|(known, _)| *known == id) {
                Some(entry) => entry.1 = waker.clone(),
                None => waiters.push((id, waker.clone())),
            }
        }
    }

    fn unregister(&self, id: u64) {
        for handle in self.chain() {
            handle.node.waiters().retain(|(known, _)| *known != id);
        }
    }
}

pub struct Cancelled {
    handle: CancelHandle,
    id: u64,
    registered: Option<Waker>,
}

impl Future for Cancelled {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.handle.is_cancelled() {
            return Poll::Ready(());
        }
        let stale = this
            .registered
            .as_ref()
            .is_none_or(|known| !known.will_wake(cx.waker()));
        if stale {
            this.handle.register(this.id, cx.waker());
            this.registered = Some(cx.waker().clone());
        }
        if this.handle.is_cancelled() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl Cancelled {
    fn release(&mut self) {
        if self.registered.take().is_some() {
            self.handle.unregister(self.id);
        }
    }
}

impl Drop for Cancelled {
    fn drop(&mut self) {
        self.release();
    }
}

pub struct Scoped<F> {
    future: Pin<Box<F>>,
    cancelled: Cancelled,
}

impl<F: Future> Future for Scoped<F> {
    type Output = HarnessResult<F::Output>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if Pin::new(&mut this.cancelled).poll(cx).is_ready() {
            return Poll::Ready(Err(HarnessError::Cancelled {
                reason: "execution context cancelled".into(),
            }));
        }
        let polled = this.future.as_mut().poll(cx);
        if polled.is_ready() {
            this.cancelled.release();
        }
        polled.map(Ok)
    }
}

#[cfg(test)]
mod tests;
