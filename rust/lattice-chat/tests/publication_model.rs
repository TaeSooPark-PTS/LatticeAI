#![allow(dead_code)]

#[path = "../src/publication/gate.rs"]
mod gate;

mod sync {
    use std::cell::Cell;
    use std::time::Duration;

    pub use loom::sync::{Arc, Mutex, MutexGuard};

    thread_local! {
        pub static WITHOUT_FENCES: Cell<bool> = const { Cell::new(false) };
    }

    pub mod atomic {
        pub use loom::sync::atomic::{AtomicU32, AtomicU64, Ordering};

        pub fn fence(ordering: Ordering) {
            if !super::WITHOUT_FENCES.get() {
                loom::sync::atomic::fence(ordering);
            }
        }
    }

    pub struct Patience(u32);

    impl Patience {
        pub fn new(_limit: Duration) -> Self {
            Self(2)
        }

        pub fn wait(&mut self) -> bool {
            loom::thread::yield_now();
            self.0 = self.0.saturating_sub(1);
            self.0 > 0
        }
    }
}

use gate::{PublicationGate, PublicationPermit};
use loom::cell::UnsafeCell;
use loom::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

fn scope(name: &str) -> String {
    name.to_owned()
}

struct Reader(UnsafeCell<u32>);

impl Reader {
    fn new() -> Arc<Self> {
        Arc::new(Self(UnsafeCell::new(0)))
    }

    fn publish(&self, permit: &PublicationPermit) -> bool {
        let Ok(_guard) = permit.enter() else {
            return false;
        };
        self.0.with(|_| ());
        true
    }

    fn closed_for_good(&self) {
        self.0.with_mut(|_| ());
    }
}

fn exhaustively(check: impl Fn() + Sync + Send + 'static) -> usize {
    explore(loom::model::Builder::new(), check)
}

fn explore(model: loom::model::Builder, check: impl Fn() + Sync + Send + 'static) -> usize {
    let orders = std::sync::Arc::new(AtomicUsize::new(0));
    let seen = orders.clone();
    model.check(move || {
        seen.fetch_add(1, Ordering::SeqCst);
        check();
    });
    orders.load(Ordering::SeqCst)
}

fn revoke_against_publishers(publishers: usize, revoke: fn(&PublicationGate) -> bool) {
    let gate = Arc::new(PublicationGate::default());
    let reader = Reader::new();
    let threads: Vec<_> = (0..publishers)
        .map(|_| {
            let permit = gate.permit(&[scope("w")]).unwrap();
            let reader = reader.clone();
            loom::thread::spawn(move || {
                reader.publish(&permit);
            })
        })
        .collect();
    if revoke(&gate) {
        reader.closed_for_good();
    }
    for thread in threads {
        thread.join().unwrap();
    }
}

#[test]
fn nothing_is_published_once_a_revocation_has_drained() {
    let orders = exhaustively(|| revoke_against_publishers(1, |gate| gate.revoke("w").drained));
    assert!(orders > 10, "{orders}");
}

#[test]
fn two_publishers_stop_at_a_revocation_within_two_forced_switches() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(2);
    let orders = explore(model, || {
        revoke_against_publishers(2, |gate| gate.revoke("w").drained)
    });
    assert!(orders > 100, "{orders}");
}

#[test]
fn nothing_is_published_once_every_scope_was_revoked() {
    exhaustively(|| revoke_against_publishers(1, PublicationGate::revoke_all));
}

#[test]
fn nothing_is_published_once_a_scope_was_closed() {
    exhaustively(|| revoke_against_publishers(1, |gate| gate.close("w").drained));
}

fn late_publications(without_fences: bool) -> usize {
    let late = std::sync::Arc::new(AtomicUsize::new(0));
    let found = late.clone();
    sync::WITHOUT_FENCES.set(without_fences);
    loom::model(move || {
        let gate = Arc::new(PublicationGate::default());
        let closed = std::sync::Arc::new(AtomicBool::new(false));
        let permit = gate.permit(&[scope("w")]).unwrap();
        let publisher = {
            let (closed, found) = (closed.clone(), found.clone());
            loom::thread::spawn(move || {
                if let Ok(_guard) = permit.enter() {
                    found.fetch_add(closed.load(Ordering::SeqCst).into(), Ordering::SeqCst);
                }
            })
        };
        if gate.revoke("w").drained {
            closed.store(true, Ordering::SeqCst);
        }
        publisher.join().unwrap();
    });
    sync::WITHOUT_FENCES.set(false);
    late.load(Ordering::SeqCst)
}

#[test]
fn leaving_the_fences_out_is_found() {
    assert_eq!(late_publications(false), 0);
    assert!(late_publications(true) > 0);
}

#[test]
fn a_permit_taken_during_a_closure_is_dead_afterwards_and_a_new_one_works() {
    exhaustively(|| {
        let gate = Arc::new(PublicationGate::default());
        let closing = {
            let gate = gate.clone();
            loom::thread::spawn(move || {
                gate.close("w");
                gate.reopen("w");
            })
        };
        let during = gate.permit(&[scope("w")]);
        let early = gate.permit(&[scope("w")]);
        closing.join().unwrap();
        let after = gate.permit(&[scope("w")]).unwrap();
        assert!(after.check().is_ok());
        if let (Ok(during), Err(_)) = (during, early) {
            assert!(during.check().is_err());
        }
    });
}

#[test]
fn a_refused_publication_under_two_scopes_leaves_none_in_flight() {
    exhaustively(|| {
        let gate = Arc::new(PublicationGate::default());
        let permit = gate.permit(&[scope("u"), scope("w")]).unwrap();
        let reader = Reader::new();
        let publisher = {
            let reader = reader.clone();
            loom::thread::spawn(move || reader.publish(&permit))
        };
        let drained = gate.revoke("w").drained;
        publisher.join().unwrap();
        if drained {
            reader.closed_for_good();
        }
        assert!(gate.revoke("u").drained);
        assert!(gate.revoke("w").drained);
    });
}
