use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lattice_harness_api::HarnessResult;

/// Which model of which owner. A loaded model is never shared between owners.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub domain: String,
    pub model: String,
    pub voice: usize,
    /// The language that a recogniser was opened for.
    pub language: Option<String>,
}

struct Idle<T> {
    slot: Slot,
    item: T,
    since: Instant,
}

/// Loaded models that wait to be used again.
pub struct Pool<T>(Arc<Mutex<Vec<Idle<T>>>>);

impl<T> Clone for Pool<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Default for Pool<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> Pool<T> {
    /// Takes the model out of the pool, or opens it.
    pub fn take(
        &self,
        slot: Slot,
        open: impl FnOnce() -> HarnessResult<T>,
    ) -> HarnessResult<Lease<T>> {
        let found = {
            let mut idle = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            idle.iter()
                .position(|each| each.slot == slot)
                .map(|place| idle.swap_remove(place).item)
        };
        let item = match found {
            Some(item) => item,
            None => open()?,
        };
        Ok(Lease {
            slot,
            item: Some(item),
            pool: self.clone(),
        })
    }

    /// Unloads what nobody used for `limit`, and says how many are left.
    pub fn sweep(&self, limit: Duration) -> usize {
        let (old, left) = {
            let mut idle = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let (old, kept) = std::mem::take(&mut *idle)
                .into_iter()
                .partition::<Vec<_>, _>(|each| each.since.elapsed() >= limit);
            *idle = kept;
            (old, idle.len())
        };
        drop(old);
        left
    }
}

/// A model in use. It goes back to the pool when this is dropped.
pub struct Lease<T> {
    slot: Slot,
    item: Option<T>,
    pool: Pool<T>,
}

impl<T> Deref for Lease<T> {
    type Target = Option<T>;

    fn deref(&self) -> &Option<T> {
        &self.item
    }
}

impl<T> DerefMut for Lease<T> {
    fn deref_mut(&mut self) -> &mut Option<T> {
        &mut self.item
    }
}

impl<T> Drop for Lease<T> {
    fn drop(&mut self) {
        if let Some(item) = self.item.take() {
            self.pool
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Idle {
                    slot: self.slot.clone(),
                    item,
                    since: Instant::now(),
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use lattice_harness_api::HarnessError;

    use super::*;

    fn slot(domain: &str) -> Slot {
        Slot {
            domain: domain.into(),
            model: "m".into(),
            voice: 0,
            language: None,
        }
    }

    #[test]
    fn a_model_is_used_again_only_by_its_owner() {
        let pool = Pool::default();
        drop(pool.take(slot("home"), || Ok(1)).expect("open"));
        let other = pool.take(slot("work"), || Ok(2)).expect("open");
        assert_eq!(*other, Some(2));
        let again = pool
            .take(slot("home"), || Err(HarnessError::internal("no")))
            .expect("reuse");
        assert_eq!(*again, Some(1));
        let second = pool.take(slot("home"), || Ok(3)).expect("open");
        assert_eq!(*second, Some(3));
        assert!(pool
            .take(slot("x"), || Err(HarnessError::internal("no")))
            .is_err());
    }

    #[test]
    fn idle_models_are_unloaded_and_used_ones_are_not() {
        let pool = Pool::default();
        let lease = pool.take(slot("home"), || Ok(1)).expect("open");
        assert_eq!(pool.sweep(Duration::ZERO), 0);
        drop(lease);
        assert_eq!(pool.sweep(Duration::from_secs(60)), 1);
        assert_eq!(pool.sweep(Duration::ZERO), 0);
    }
}
