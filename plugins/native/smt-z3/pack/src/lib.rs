//! Checks budgets, schedules, access policies and logic with the solver Z3.
//!
//! An answer is an example that was computed again without Z3, a set of rules that a second run
//! found contradictory as well, or "unknown". It is never a guess.

pub mod access;
pub mod check;
pub mod input;
pub mod language;
pub mod number;
pub mod problem;
pub mod schedule;
pub mod solve;
pub mod time;

use std::time::Duration;

use lattice_pack_sdk::{input as read, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::Deserialize;

use crate::solve::{Limits, Session, MEMORY_MIB};

/// The pack.
#[derive(Debug, Default)]
pub struct SmtZ3;

#[derive(Deserialize)]
struct LimitsInput {
    #[serde(default = "usual_time")]
    seconds: u64,
    #[serde(default)]
    max_steps: Option<u32>,
}

fn usual_time() -> u64 {
    10
}

impl Pack for SmtZ3 {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        let limits: LimitsInput = read(request)?;
        let session = Session::new(Limits {
            time: Duration::from_secs(limits.seconds),
            memory_mib: MEMORY_MIB,
            steps: limits.max_steps,
        });
        match request.action.as_str() {
            "check" => Outcome::of(&check::check(host, &session, &read(request)?)?),
            "schedule" => Outcome::of(&schedule::schedule(host, &session, &read(request)?)?),
            "access" => Outcome::of(&access::access(host, &session, &read(request)?)?),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
