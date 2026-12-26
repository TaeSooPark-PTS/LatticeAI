//! Carries withdrawals from the graph's commit log to everything cached from the graph.
//!
//! A withdrawal is a commit that removed a record or changed who may see one. Following the log
//! costs two short reads while nothing changed, and it also sees the commits of other processes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use lattice_base::runtime::{epoch, lock};
use lattice_base::sha256_hex;
use lattice_base::store::CoreError;
use lattice_store_api::epoch::{GraphEpoch, GraphTouch, GLOBAL_SCOPE};
use rusqlite::Connection;

use crate::graph_write::outbox::{read_epoch, read_outbox};
use crate::DEFAULT_WORKSPACE_ID;

/// A reader further behind than this drops everything instead of reading the log.
const FOLLOWED_COMMITS: u64 = 10_000;

/// The sequence each graph was followed up to in this process, by lineage.
static FOLLOWED: Mutex<BTreeMap<[u8; 16], u64>> = Mutex::new(BTreeMap::new());

/// How the log names a record.
///
/// An identifier can hold words of the record, and the log outlives a deletion.
pub fn record_mark(id: &str) -> String {
    let mut mark = sha256_hex(&[id]);
    mark.truncate(32);
    mark
}

/// What was withdrawn between two positions of the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Withdrawn {
    /// The newest withdrawals. Empty when there was none.
    Records(Withdrawals),
    /// The log does not reach back far enough, or it is another graph.
    Everything,
}

/// The sequence of the newest withdrawal of each kind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Withdrawals {
    /// By workspace scope, whatever was withdrawn there.
    pub scopes: BTreeMap<String, u64>,
    /// By workspace scope, only the withdrawals that named no records and so concern all of them.
    pub whole_scopes: BTreeMap<String, u64>,
    /// By the node that a withdrawn record belongs to.
    pub records: BTreeMap<String, u64>,
}

impl Withdrawals {
    fn add(&mut self, touch: GraphTouch, seq: u64) {
        if touch.records.is_empty() {
            self.whole_scopes.insert(touch.scope.clone(), seq);
        }
        for record in touch.records {
            self.records.insert(record, seq);
        }
        self.scopes.insert(touch.scope, seq);
    }
}

/// Reads what was withdrawn after `from`, and the position that is now followed.
///
/// Returns `None` for a store that has no commit log yet.
pub fn withdrawn_since(
    conn: &Connection,
    from: Option<GraphEpoch>,
) -> Result<Option<(GraphEpoch, Withdrawn)>, CoreError> {
    let Some(now) = read_epoch(conn)? else {
        return Ok(None);
    };
    let everything = Ok(Some((now, Withdrawn::Everything)));
    let Some(from) = from.filter(|from| from.lineage == now.lineage && from.seq <= now.seq) else {
        return everything;
    };
    let behind = now.seq - from.seq;
    if behind > FOLLOWED_COMMITS {
        return everything;
    }
    let mut found = Withdrawals::default();
    if behind > 0 {
        let entries = read_outbox(conn, from.seq, usize::try_from(behind).unwrap_or(0))?;
        if entries.first().map(|entry| entry.seq) != Some(from.seq + 1) {
            return everything;
        }
        for entry in entries {
            for touch in entry.effects {
                if touch.visibility_changed {
                    found.add(touch, entry.seq);
                }
            }
        }
    }
    Ok(Some((now, Withdrawn::Records(found))))
}

/// Ends every cached prompt that a withdrawal since the last call concerns.
///
/// Call it after a commit and before reading the context of a turn. A graph that this process
/// follows for the first time ends all of them, because its earlier commits were not seen.
pub fn retire_withdrawn(conn: &Connection) -> Result<(), CoreError> {
    let mut followed = lock(&FOLLOWED);
    let Some(lineage) = crate::graph_write::read_lineage(conn)? else {
        return Ok(());
    };
    let from = followed
        .get(&lineage)
        .map(|seq| GraphEpoch { lineage, seq: *seq });
    let Some((now, withdrawn)) = withdrawn_since(conn, from)? else {
        return Ok(());
    };
    match withdrawn {
        Withdrawn::Everything => epoch::retire_every_workspace(),
        Withdrawn::Records(found) => retire(&found.scopes.into_keys().collect()),
    }
    followed.insert(now.lineage, now.seq);
    Ok(())
}

/// Does what [`retire_withdrawn`] does and returns a position that this reached at least.
pub fn follow(conn: &Connection) -> Result<Option<GraphEpoch>, CoreError> {
    let reached = read_epoch(conn)?;
    retire_withdrawn(conn)?;
    Ok(reached)
}

/// Whether nothing was withdrawn after `since` that a prompt kept under the workspace with this
/// [`epoch::workspace_tag`] could contain.
pub fn holds(conn: &Connection, since: GraphEpoch, workspace: u64) -> Result<bool, CoreError> {
    let Some((_, Withdrawn::Records(Withdrawals { scopes, .. }))) =
        withdrawn_since(conn, Some(since))?
    else {
        return Ok(false);
    };
    let concerns =
        |scope: &String| scope == GLOBAL_SCOPE || epoch::workspace_tag(scope) == workspace;
    let default = workspace == epoch::workspace_tag(DEFAULT_WORKSPACE_ID);
    Ok(scopes.is_empty() || !(default || scopes.keys().any(concerns)))
}

/// Prompts of a reader who named no workspace are kept under the default one, although that
/// reader may see all of them, so a withdrawal anywhere also ends the prompts kept there.
fn retire(scopes: &BTreeSet<String>) {
    if scopes.contains(GLOBAL_SCOPE) {
        epoch::retire_every_workspace();
    } else if !scopes.is_empty() {
        let default = DEFAULT_WORKSPACE_ID.to_string();
        for scope in scopes.iter().chain([&default]) {
            epoch::retire_workspace(scope);
        }
    }
}
