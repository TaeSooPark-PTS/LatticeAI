#![allow(dead_code)]

mod sync {
    use std::cell::Cell;

    pub use loom::sync::Arc;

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
}

#[path = "../src/action.rs"]
pub mod action;
#[path = "../src/actor.rs"]
pub mod actor;
#[path = "../src/clock.rs"]
pub mod clock;
#[path = "../src/consent.rs"]
pub mod consent;
#[path = "../src/coords.rs"]
pub mod coords;
#[path = "../src/digest.rs"]
pub mod digest;
#[path = "../src/held.rs"]
pub mod held;
#[path = "../src/layout.rs"]
pub mod layout;
#[path = "../src/lease.rs"]
pub mod lease;
#[path = "../src/permit.rs"]
pub mod permit;
#[path = "../src/physical.rs"]
pub mod physical;
#[path = "../src/port.rs"]
pub mod port;
#[path = "../src/predicates.rs"]
pub mod predicates;
#[path = "../src/sink.rs"]
pub mod sink;
#[path = "../src/target.rs"]
pub mod target;
#[path = "../src/word.rs"]
pub mod word;

#[path = "models/lease.rs"]
mod lease_model;
#[path = "models/ledger.rs"]
mod ledger_model;
