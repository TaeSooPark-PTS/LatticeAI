//! What holds for every state that a scope can have.
//!
//! These are proofs about one thread at a time. That a publisher and a revoker see each other in
//! time is a question of memory order, which `tests/publication_model.rs` answers.

use super::*;

const SCOPES: usize = 3;

fn any_slot() -> ScopeSlot {
    let inflight: u32 = kani::any();
    kani::assume(inflight < u32::MAX);
    ScopeSlot {
        state: AtomicU64::new(kani::any()),
        inflight: AtomicU32::new(inflight),
    }
}

fn read(slot: &ScopeSlot) -> (u64, u32) {
    (
        slot.state.load(Ordering::Acquire),
        slot.inflight.load(Ordering::Acquire),
    )
}

#[kani::proof]
#[kani::unwind(3)]
fn no_permit_survives_a_revocation_a_closure_or_a_reopening() {
    let slot = any_slot();
    let (issued, inflight) = read(&slot);
    kani::assume(issued & CLOSED == 0);
    let closed: bool = kani::any();
    if closed {
        slot.close();
        assert_eq!(read(&slot).0 & CLOSED, CLOSED);
        assert!(!slot.enter(issued));
        if kani::any() {
            slot.state.fetch_and(!CLOSED, Ordering::AcqRel);
        }
    } else {
        slot.end_epoch();
        assert_eq!(read(&slot).0 & CLOSED, 0);
    }
    assert!(!slot.enter(issued));
    let after = read(&slot);
    assert_eq!(
        after.0 >> 1,
        (issued >> 1).wrapping_add(1) & (u64::MAX >> 1)
    );
    assert_eq!(after.1, inflight);
}

#[kani::proof]
#[kani::unwind(3)]
fn a_revocation_never_opens_a_closed_scope() {
    let slot = any_slot();
    let (state, _) = read(&slot);
    slot.end_epoch();
    assert_eq!(read(&slot).0 & CLOSED, state & CLOSED);
    slot.close();
    assert_eq!(read(&slot).0 & CLOSED, CLOSED);
}

/// Three scopes, the most that one answer is published under.
#[kani::proof]
#[kani::unwind(5)]
fn an_answer_is_published_only_while_every_scope_is_as_it_was() {
    let slots: [Arc<ScopeSlot>; SCOPES] = std::array::from_fn(|_| Arc::new(any_slot()));
    let before: [(u64, u32); SCOPES] = std::array::from_fn(|index| read(&slots[index]));
    let issued: [u64; SCOPES] = kani::any();
    let permit = PublicationPermit {
        slots: (0..SCOPES)
            .map(|index| (Arc::clone(&slots[index]), issued[index]))
            .collect(),
    };
    let any: usize = kani::any_where(|index| *index < SCOPES);
    let unchanged = (0..SCOPES).all(|index| before[index].0 == issued[index]);
    match permit.enter() {
        Ok(guard) => {
            assert!(unchanged);
            assert_eq!(read(&slots[any]), (before[any].0, before[any].1 + 1));
            drop(guard);
        }
        Err(error) => {
            assert!(!unchanged);
            assert_eq!(error, Revoked::Scope);
        }
    }
    assert_eq!(read(&slots[any]), before[any]);
    kani::cover!(unchanged);
    std::mem::forget((permit, slots));
}
