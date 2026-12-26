use lattice_control_core::word::{LeaseWord, ReserveError, WordState};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

#[test]
fn the_word_sits_on_its_own_cache_line() {
    assert_eq!(std::mem::align_of::<LeaseWord>(), 64);
    assert_eq!(std::mem::size_of::<LeaseWord>(), 64);
}

#[test]
fn concurrent_reservations_never_exceed_the_budget() {
    let word = Arc::new(LeaseWord::new(3, 100));
    let granted = Arc::new(AtomicU32::new(0));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (word, granted) = (word.clone(), granted.clone());
            std::thread::spawn(move || {
                for _ in 0..100 {
                    if word.reserve(3, u16::MAX).is_ok() {
                        granted.fetch_add(1, Ordering::Relaxed);
                        word.settle(3, true);
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(granted.load(Ordering::Relaxed), 100);
    assert_eq!(word.reserve(3, 1), Err(ReserveError::Exhausted));
    assert_eq!(word.load().inflight, 0);
}

#[test]
fn revocation_wins_over_an_open_reservation_and_refunds_nothing() {
    let word = LeaseWord::new(1, 5);
    word.reserve(1, 1).unwrap();
    assert_eq!(word.reserve(1, 1), Err(ReserveError::TooManyInflight));
    assert_eq!(word.revoke(), 2);
    assert_eq!(word.reserve(1, 1), Err(ReserveError::Revoked));
    word.settle(1, false);
    let state = word.load();
    assert_eq!((state.remaining, state.inflight), (4, 0));
}

#[test]
fn an_unused_reservation_is_refunded_and_a_stray_settle_is_ignored() {
    let word = LeaseWord::new(1, 1);
    word.reserve(1, 1).unwrap();
    word.settle(1, false);
    assert_eq!(word.load().remaining, 1);
    word.settle(1, false);
    assert_eq!(
        word.load(),
        WordState {
            generation: 1,
            remaining: 1,
            inflight: 0
        }
    );
}

#[test]
fn the_generation_wraps_without_touching_the_other_counters() {
    let word = LeaseWord::new(0x00ff_ffff, 7);
    assert_eq!(word.revoke(), 0);
    assert_eq!(word.load().remaining, 7);
}
