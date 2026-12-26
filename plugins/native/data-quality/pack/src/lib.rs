//! Finds what is wrong with tables and what changed in them.
//!
//! Tables enter as Arrow IPC and are read batch by batch, two or three times. What is kept in
//! between are summaries of a fixed size, so that a table of any length fits into the same
//! memory. Counts, extremes, histograms and keys are exact; quantiles and the number of different
//! values of large columns are close estimates, and the answer says so.

use lattice_pack_sdk::{input, Host, Outcome, Pack, PackError, PackResult, Request};
use serde::{Deserialize, Serialize};

pub mod bins;
pub mod column;
pub mod compare;
pub mod drift;
pub mod hash;
pub mod issues;
pub mod keys;
pub mod measure;
pub mod message;
pub mod number;
pub mod profile;
pub mod rules;
pub mod sketch;
pub mod snapshot;
pub mod table;
pub mod text;
pub mod verdict;

#[derive(Default)]
pub struct DataQuality;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotsInput {
    name: Option<String>,
}

#[derive(Serialize)]
struct SnapshotsOutput {
    snapshots: Vec<snapshot::Kept>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ForgetInput {
    name: String,
    taken_ms: Option<u64>,
}

#[derive(Serialize)]
struct ForgetOutput {
    deleted: u64,
}

impl Pack for DataQuality {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "profile" => profile::profile(host, request, &input(request)?),
            "compare" => compare::compare(host, request, &input(request)?),
            "check" => rules::check(host, request, &input(request)?),
            "snapshots" => {
                let wanted: SnapshotsInput = input(request)?;
                Outcome::of(&SnapshotsOutput {
                    snapshots: snapshot::list(host, wanted.name.as_deref())?,
                })
            }
            "forget" => {
                let wanted: ForgetInput = input(request)?;
                Outcome::of(&ForgetOutput {
                    deleted: snapshot::forget(host, &wanted.name, wanted.taken_ms)?,
                })
            }
            other => Err(PackError::unsupported(format!("no action `{other}`"))),
        }
    }
}
