//! The single atomic word that every permit is taken from.

use crate::sync::atomic::{AtomicU64, Ordering};

const INFLIGHT_BITS: u32 = 16;
const REMAINING_BITS: u32 = 24;
const INFLIGHT_MASK: u64 = (1 << INFLIGHT_BITS) - 1;
const REMAINING_MASK: u64 = (1 << REMAINING_BITS) - 1;
const ONE_GENERATION: u64 = 1 << (INFLIGHT_BITS + REMAINING_BITS);
const ONE_REMAINING: u64 = 1 << INFLIGHT_BITS;

/// `[generation:24 | remaining:24 | inflight:16]` on its own cache line.
///
/// Revocation is one `fetch_add` and never waits for the actor, so a kill
/// switch or a physical key press cannot be delayed by a busy queue.
#[derive(Debug)]
#[repr(align(64))]
pub struct LeaseWord(AtomicU64);

/// The three counters at one instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WordState {
    pub generation: u32,
    pub remaining: u32,
    pub inflight: u16,
}

/// Why nothing could be reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReserveError {
    Revoked,
    Exhausted,
    TooManyInflight,
}

fn unpack(word: u64) -> WordState {
    WordState {
        generation: (word >> (INFLIGHT_BITS + REMAINING_BITS)) as u32,
        remaining: ((word >> INFLIGHT_BITS) & REMAINING_MASK) as u32,
        inflight: (word & INFLIGHT_MASK) as u16,
    }
}

impl LeaseWord {
    /// A fresh word. `remaining` is capped to the 24 bits it is stored in.
    pub fn new(generation: u32, remaining: u32) -> Self {
        let generation = u64::from(generation & REMAINING_MASK as u32);
        let remaining = u64::from(remaining).min(REMAINING_MASK);
        Self(AtomicU64::new(
            generation << (INFLIGHT_BITS + REMAINING_BITS) | remaining << INFLIGHT_BITS,
        ))
    }

    pub fn load(&self) -> WordState {
        unpack(self.0.load(Ordering::Acquire))
    }

    /// Ends the current generation at once and returns the new one.
    pub fn revoke(&self) -> u32 {
        unpack(
            self.0
                .fetch_add(ONE_GENERATION, Ordering::AcqRel)
                .wrapping_add(ONE_GENERATION),
        )
        .generation
    }

    /// Takes one action of `generation`, holding at most `max_inflight`.
    pub fn reserve(&self, generation: u32, max_inflight: u16) -> Result<(), ReserveError> {
        let mut current = self.0.load(Ordering::Acquire);
        loop {
            let state = unpack(current);
            if state.generation != generation {
                return Err(ReserveError::Revoked);
            }
            if state.remaining == 0 {
                return Err(ReserveError::Exhausted);
            }
            if state.inflight >= max_inflight {
                return Err(ReserveError::TooManyInflight);
            }
            match self.0.compare_exchange_weak(
                current,
                current - ONE_REMAINING + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(()),
                Err(actual) => current = actual,
            }
        }
    }

    /// Returns one reservation. An unused one of the same generation is
    /// refunded; after a revocation nothing comes back.
    pub fn settle(&self, generation: u32, used: bool) {
        let mut current = self.0.load(Ordering::Acquire);
        loop {
            let state = unpack(current);
            let Some(mut next) = (state.inflight > 0).then(|| current - 1) else {
                return;
            };
            if !used
                && state.generation == generation
                && u64::from(state.remaining) < REMAINING_MASK
            {
                next += ONE_REMAINING;
            }
            match self
                .0
                .compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }
}

#[cfg(kani)]
#[path = "word/proofs.rs"]
mod proofs;
