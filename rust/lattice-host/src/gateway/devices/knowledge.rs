//! The workspace of this device as documents, and what happens when two devices disagree.

use std::collections::BTreeSet;
use std::sync::Arc;

use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::device_sync::{
    is_kept, scan_shared, SharedInto, SharedOutcome, SharedPart, SharedTarget,
};
use lattice_graph_store::graph_write::GraphWriter;
use lattice_platform::review_queue::store::{
    create_review_item, load_review_item, update_review_item,
};
use lattice_platform::review_queue::GovernanceState;
use lattice_sync::ledger::{
    Conflict, Fate, Ledger, LocalDocument, Outcome, Projection, Space, Target,
};
use lattice_sync::replica::Edit;
use lattice_sync::{hex_id, Error, Id, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const REVIEW: &str = "device_sync";
const REVIEW_KIND: &str = "device_conflict";
const NOTE: &str = "conflict-review";
const MOST_PREVIEW: usize = 600;

/// What a workspace offers to the devices that share it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    /// Only knowledge that changed within so many days.
    pub days: Option<u32>,
    /// Only what these saved collections find.
    pub collections: Option<Vec<String>>,
}

impl Policy {
    pub fn of(space: &Space) -> Self {
        serde_json::from_value(space.policy.clone()).unwrap_or_default()
    }

    /// The time from which on knowledge counts as recent, as the graph writes it.
    pub fn since(&self, now: i64) -> Option<String> {
        self.days
            .map(|days| stamp(now.saturating_sub(i64::from(days) * 86_400)))
    }
}

/// The local time in the way the graph counts it.
pub fn local_now() -> i64 {
    lattice_base::pytime::naive_local_secs_now()
}

/// A time in the way the graph writes it.
pub fn stamp(seconds: i64) -> String {
    lattice_base::pytime::iso_seconds_for(seconds)
}

/// One shared workspace of the graph.
pub struct Knowledge<'a> {
    pub graph: &'a GraphWriter,
    pub space: &'a Space,
    /// The nodes of the chosen collections. Nothing means all of them.
    pub only: Option<BTreeSet<String>>,
    pub now: i64,
}

fn failed(error: &CoreError) -> Error {
    tracing::warn!("shared knowledge could not be read or written: {error}");
    Error::Storage
}

impl Projection for Knowledge<'_> {
    fn scan(&self, each: &mut dyn FnMut(LocalDocument) -> Result<()>) -> Result<()> {
        let part = SharedPart {
            workspace: self.space.workspace.clone(),
            only: self.only.clone(),
            since: Policy::of(self.space).since(self.now),
        };
        let mut refused = Ok(());
        let scanned = self.graph.store().with_read_conn(|conn| {
            scan_shared(conn, &part, &mut |found| {
                refused = each(LocalDocument {
                    name: found.name,
                    stamp: found.stamp,
                    value: found.value,
                });
                refused.map_err(|error| CoreError::Runtime(error.to_string()))
            })
        });
        refused?;
        scanned.map_err(|error| failed(&error))
    }

    fn fate(&self, name: &str) -> Result<Fate> {
        let kept = self
            .graph
            .store()
            .with_read_conn(|conn| is_kept(conn, &self.space.workspace, name))
            .map_err(|error| failed(&error))?;
        Ok(if kept { Fate::Kept } else { Fate::Withdrawn })
    }

    fn apply(&self, targets: &[Target<'_>]) -> Result<Vec<Outcome>> {
        // WHY: a relation needs both of its ends, and a node that goes takes its relations along.
        let mut order: Vec<usize> = (0..targets.len()).collect();
        order.sort_by_key(|at| targets[*at].name.starts_with("edge:"));
        let sorted: Vec<SharedTarget<'_>> = order
            .iter()
            .map(|at| SharedTarget {
                name: targets[*at].name,
                expected: targets[*at].expected,
                stamp: targets[*at].stamp,
                value: targets[*at].value,
            })
            .collect();
        let into = SharedInto {
            workspace: &self.space.workspace,
            owner: Some(self.space.owner.as_str()).filter(|owner| !owner.is_empty()),
        };
        let done = self
            .graph
            .apply_shared(into, &sorted, &Ledger::content_digest)
            .map_err(|error| failed(&error))?;
        let mut outcomes = vec![Outcome::Changed; targets.len()];
        for (at, outcome) in order.into_iter().zip(done) {
            outcomes[at] = match outcome {
                SharedOutcome::Done => Outcome::Done,
                SharedOutcome::Changed => Outcome::Changed,
                SharedOutcome::Blocked(reason) => Outcome::Blocked(reason.into()),
            };
        }
        Ok(outcomes)
    }
}

fn title(content: &Value) -> Option<String> {
    let title = content["title"].as_str()?.trim();
    (!title.is_empty()).then(|| title.to_owned())
}

fn text_of(content: &Value) -> String {
    let chunks = content["chunks"].as_array().into_iter().flatten();
    let text: Vec<&str> = chunks.filter_map(|chunk| chunk["text"].as_str()).collect();
    let text = if text.is_empty() {
        content["summary"].as_str().unwrap_or_default().to_owned()
    } else {
        text.join("\n")
    };
    text.chars().take(MOST_PREVIEW).collect()
}

fn describe_branch(branch: &Edit, is_shown: bool) -> Value {
    let content = Conflict::content(branch)
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .unwrap_or_default();
    json!({
        "branch": hex_id(branch.digest()),
        "changed_at": branch.stamp,
        "deleted": branch.is_deletion(),
        "shown": is_shown,
        "title": title(&content),
        "text": text_of(&content),
    })
}

/// A conflict with all of its branches, for a person to choose from.
pub fn describe_conflict(conflict: &Conflict) -> Value {
    let shown = lattice_sync::replica::shown(&conflict.branches).map(Edit::digest);
    let branches: Vec<Value> = conflict
        .branches
        .iter()
        .map(|branch| describe_branch(branch, Some(branch.digest()) == shown))
        .collect();
    let title = branches.iter().find_map(|branch| branch["title"].as_str());
    let relation = conflict.name.strip_prefix("edge:");
    json!({
        "document": hex_id(conflict.document),
        "title": title.map(str::to_owned).or_else(|| relation.map(|name| name.replace('\u{1f}', " · "))),
        "branches": branches,
    })
}

/// Names one state of a conflict, so that the same one is not put into the queue twice.
fn note_id(space: Id, document: Id) -> Id {
    lattice_sync::replica::digest(&[space, document].concat())
}

/// Names the versions of a conflict, so that an approval counts only for those a person saw.
fn versions(conflict: &Conflict) -> String {
    let mut all: Vec<Id> = conflict.branches.iter().map(Edit::digest).collect();
    all.sort_unstable();
    hex_id(lattice_sync::replica::digest(&all.concat()))
}

/// Takes an item out of the queue that asks about something that is over.
fn close_item(governance: &GovernanceState, item: &str) {
    let closed = update_review_item(governance, item, None, "resolve", |item| {
        if item["status"] == "pending" || item["status"] == "snoozed" {
            item["status"] = json!("approved");
        }
    });
    if closed.is_err() {
        tracing::debug!("a review item about devices was gone already");
    }
}

/// Keeps the review queue in step with the conflicts of a workspace. A conflict that a person
/// approves there keeps the version that is shown.
pub fn review(
    governance: &GovernanceState,
    ledger: &Ledger,
    space: &Space,
    now: i64,
) -> Result<bool> {
    let conflicts = ledger.conflicts(space.id)?;
    let mut settled = false;
    let mut open = BTreeSet::new();
    for conflict in &conflicts {
        let note = note_id(space.id, conflict.document);
        open.insert(note);
        let Some(noted) = ledger.noted(NOTE, note)? else {
            let described = describe_conflict(conflict);
            let title = described["title"].as_str().unwrap_or("document").to_owned();
            let payload = json!({"share": hex_id(space.id), "conflict": described});
            let item = create_review_item(
                governance,
                &title,
                "Two devices changed this at the same time. Both versions are kept until you choose.",
                REVIEW,
                REVIEW_KIND,
                payload,
                json!({"share": space.name}),
                Some(space.owner.as_str()).filter(|owner| !owner.is_empty()),
                Some(&space.workspace),
            )
            .map_err(|error| {
                tracing::error!(%error, "a conflict between devices could not be put up for review");
                Error::Storage
            })?;
            let item = item["id"].as_str().unwrap_or_default();
            let kept = format!("{} {} {item}", hex_id(space.id), versions(conflict));
            ledger.once(NOTE, note, &kept)?;
            continue;
        };
        let mut parts = noted.splitn(3, ' ').skip(1);
        let (seen, item) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if seen != versions(conflict) {
            close_item(governance, item);
            ledger.undo(NOTE, note)?;
            settled = true;
            continue;
        }
        let approved =
            load_review_item(governance, item, None).is_ok_and(|item| item["status"] == "approved");
        if approved {
            if let Some(shown) = lattice_sync::replica::shown(&conflict.branches) {
                ledger.resolve(space.id, conflict.document, shown.digest(), &stamp(now))?;
                ledger.undo(NOTE, note)?;
                settled = true;
            }
        }
    }
    let own = hex_id(space.id);
    for (note, text) in ledger.notes(NOTE)? {
        let mut parts = text.splitn(3, ' ');
        if parts.next() == Some(&own) && !open.contains(&note) {
            close_item(governance, parts.nth(1).unwrap_or(""));
            ledger.undo(NOTE, note)?;
        }
    }
    Ok(settled)
}

/// Notices whether the graph changed since the last look.
pub fn graph_state(graph: &GraphWriter) -> Option<String> {
    let epoch = graph
        .store()
        .with_read_conn(lattice_graph_store::graph_write::outbox::read_epoch)
        .ok()??;
    Some(format!("{epoch:?}"))
}

/// The documents that the found nodes belong to, together with the nodes.
pub fn with_documents(
    graph: &GraphWriter,
    found: BTreeSet<String>,
) -> std::result::Result<BTreeSet<String>, CoreError> {
    graph.store().with_read_conn(|conn| {
        let mut all = found.clone();
        let mut source = conn.prepare(
            "SELECT json_extract(metadata_json, '$.source_node') FROM nodes WHERE id = ?1",
        )?;
        for id in &found {
            let document = source.query_row([id], |row| row.get::<_, Option<String>>(0));
            if let Ok(Some(document)) = document {
                all.insert(document);
            }
        }
        Ok(all)
    })
}

/// Everything that one pass over the shared workspaces needs.
pub struct Pass {
    pub graph: GraphWriter,
    pub governance: GovernanceState,
    pub ledger: Arc<Ledger>,
    pub now: i64,
}

impl Pass {
    /// Notes local changes when there may be some, applies those of other devices and reports
    /// conflicts.
    pub fn run(&self, space: &Space, only: Option<BTreeSet<String>>, changed: bool) -> Result<()> {
        let knowledge = Knowledge {
            graph: &self.graph,
            space,
            only,
            now: self.now,
        };
        let stamp = stamp(self.now);
        if changed {
            self.ledger.capture(space.id, &knowledge, &stamp)?;
        }
        let done = self.ledger.project(space.id, &knowledge)?;
        if done.waiting > 0 {
            tracing::debug!(waiting = done.waiting, "documents wait for another change");
        }
        if review(&self.governance, &self.ledger, space, self.now)? {
            self.ledger.project(space.id, &knowledge)?;
            review(&self.governance, &self.ledger, space, self.now)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_is_written_like_those_of_the_graph() {
        assert_eq!(stamp(0), "1970-01-01T00:00:00");
        assert_eq!(stamp(1_798_934_399), "2027-01-02T23:59:59");
        let policy = Policy {
            days: Some(1),
            collections: None,
        };
        assert_eq!(policy.since(86_400), Some("1970-01-01T00:00:00".into()));
        assert_eq!(Policy::default().since(86_400), None);
    }
}
