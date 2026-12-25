//! What holds for every one of the 2^64 values that the word can have.
//!
//! Every operation changes the word in one atomic step. What one step keeps from any value on is
//! therefore kept by any number of steps, whichever threads they come from.

use super::*;

fn any_word() -> LeaseWord {
    LeaseWord(AtomicU64::new(kani::any()))
}

fn outcome(before: WordState, generation: u32, max_inflight: u16) -> Result<(), ReserveError> {
    if before.generation != generation {
        Err(ReserveError::Revoked)
    } else if before.remaining == 0 {
        Err(ReserveError::Exhausted)
    } else if before.inflight >= max_inflight {
        Err(ReserveError::TooManyInflight)
    } else {
        Ok(())
    }
}

#[kani::proof]
fn a_new_word_holds_what_it_was_given() {
    let (generation, remaining): (u32, u32) = (kani::any(), kani::any());
    let state = LeaseWord::new(generation, remaining).load();
    assert_eq!(state.generation, generation & 0x00ff_ffff);
    assert_eq!(state.remaining, remaining.min(0x00ff_ffff));
    assert_eq!(state.inflight, 0);
}

#[kani::proof]
#[kani::unwind(3)]
fn a_reservation_moves_one_action_or_nothing() {
    let word = any_word();
    let before = word.load();
    let (generation, max_inflight) = (kani::any(), kani::any());
    let answer = word.reserve(generation, max_inflight);
    assert_eq!(answer, outcome(before, generation, max_inflight));
    let after = word.load();
    assert_eq!(after.generation, before.generation);
    if answer.is_ok() {
        assert_eq!(after.remaining, before.remaining - 1);
        assert_eq!(after.inflight, before.inflight + 1);
        assert!(after.inflight <= max_inflight);
    } else {
        assert_eq!(after, before);
    }
    kani::cover!(answer.is_ok());
    kani::cover!(answer == Err(ReserveError::TooManyInflight));
}

#[kani::proof]
#[kani::unwind(3)]
fn a_settlement_never_touches_another_counter() {
    let word = any_word();
    let before = word.load();
    let (generation, used) = (kani::any(), kani::any());
    word.settle(generation, used);
    let after = word.load();
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.inflight, before.inflight.saturating_sub(1));
    let refunded = before.inflight > 0
        && !used
        && before.generation == generation
        && before.remaining < 0x00ff_ffff;
    assert_eq!(after.remaining, before.remaining + u32::from(refunded));
    kani::cover!(refunded);
}

#[kani::proof]
#[kani::unwind(3)]
fn a_revocation_ends_its_generation_and_nothing_comes_back() {
    let word = any_word();
    let before = word.load();
    let told = word.revoke();
    let after = word.load();
    assert_eq!(told, after.generation);
    assert_eq!(after.generation, (before.generation + 1) & 0x00ff_ffff);
    assert_eq!(after.remaining, before.remaining);
    assert_eq!(after.inflight, before.inflight);
    let late = word.reserve(before.generation, kani::any());
    assert_eq!(late, Err(ReserveError::Revoked));
    word.settle(before.generation, kani::any());
    assert_eq!(word.load().remaining, before.remaining);
}

/// The step of the induction behind "no action is spent twice".
///
/// `spent` and `open` count what this generation has used up and what is still reserved. From any
/// state in which they add up to the budget, any next operation leaves them adding up again.
#[kani::proof]
#[kani::unwind(3)]
fn the_budget_adds_up_after_any_further_step() {
    let word = any_word();
    let before = word.load();
    let budget: u32 = kani::any();
    let (mut spent, mut open): (u32, u32) = (kani::any(), kani::any());
    kani::assume(budget <= 0x00ff_ffff && spent <= budget && open <= budget);
    kani::assume(before.remaining + spent + open == budget);
    kani::assume(u32::from(before.inflight) >= open);
    let generation = before.generation;
    match kani::any::<u8>() {
        0 => {
            if word.reserve(generation, kani::any()).is_ok() {
                open += 1;
            }
        }
        1 => {
            kani::assume(open > 0);
            let used: bool = kani::any();
            word.settle(generation, used);
            open -= 1;
            spent += u32::from(used);
        }
        2 => {
            let older: u32 = kani::any();
            kani::assume(older != generation && u32::from(before.inflight) > open);
            word.settle(older, kani::any());
        }
        _ => {
            let other: u32 = kani::any();
            kani::assume(other != generation);
            assert!(word.reserve(other, kani::any()).is_err());
        }
    }
    let after = word.load();
    assert_eq!(after.generation, generation);
    assert_eq!(after.remaining + spent + open, budget);
    assert!(spent <= budget);
    assert!(u32::from(after.inflight) >= open);
}
