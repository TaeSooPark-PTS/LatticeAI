//! Turns what happened several times into proposals for long-term memory.
//!
//! Notes of single conversations and finished runs are compared by their words, without a model.
//! A proposal only waits in `memory_reviews`. A person approves or rejects it, and what was
//! rejected is not proposed again.

use std::collections::{BTreeMap, BTreeSet};

use lattice_harness_api::ids::MemoryId;
use lattice_harness_api::memory::{
    ConsolidationReport, EpisodeStep, MemoryKind, MemoryRecord, MemoryStore, MemoryTier,
};
use lattice_harness_api::HarnessResult;
use rusqlite::{params, Connection};

use crate::memory::review;
use crate::memory::schema::{query_rows, row_by_id, storage_error};
use crate::memory::store::SqliteMemoryStore;
use crate::memory::text::token_key;

const EPISODES_READ: usize = 2_000;
const MOST_STEPS: usize = 8;
const MOST_TASK: usize = 200;
const MOST_CAUSE: usize = 160;

/// Something that may become a long-term memory once a person agrees.
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    pub text: String,
    pub tier: MemoryTier,
    pub kind: MemoryKind,
    pub tags: Vec<String>,
    /// A code that the screen explains.
    pub reason: &'static str,
    /// Names what the proposal is about, so that another wording of it counts as the same.
    pub origin: String,
}

struct Run {
    task: String,
    success: bool,
    steps: Vec<EpisodeStep>,
    cause: Option<String>,
}

fn cut(text: &str, most: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= most {
        return text;
    }
    let mut short: String = text.chars().take(most).collect();
    short.push('…');
    short
}

fn is_korean(text: &str) -> bool {
    text.chars().any(|c| ('가'..='힣').contains(&c))
}

/// The newest runs first, by the words of their task.
fn runs(conn: &Connection) -> HarnessResult<BTreeMap<String, Vec<Run>>> {
    let mut statement = conn
        .prepare(
            "SELECT task, success, steps, failure_signature FROM memory_episodes
             ORDER BY recorded_ms DESC, run_id DESC LIMIT ?1",
        )
        .map_err(storage_error)?;
    let rows = statement
        .query_map(params![EPISODES_READ as i64], |row| {
            Ok(Run {
                task: row.get(0)?,
                success: row.get::<_, i64>(1)? != 0,
                steps: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default(),
                cause: row.get(3)?,
            })
        })
        .map_err(storage_error)?;
    let mut found: BTreeMap<String, Vec<Run>> = BTreeMap::new();
    for run in rows {
        let run = run.map_err(storage_error)?;
        let key = token_key(&run.task);
        if !key.is_empty() {
            found.entry(key).or_default().push(run);
        }
    }
    Ok(found)
}

fn way(run: &Run) -> Vec<&str> {
    let mut steps: Vec<&str> = run
        .steps
        .iter()
        .filter(|step| step.success)
        .map(|step| step.action.trim())
        .filter(|action| !action.is_empty())
        .collect();
    steps.dedup();
    steps.truncate(MOST_STEPS);
    steps
}

/// What the runs of one task have in common. The last outcome decides which way it is told.
fn lesson(key: &str, runs: &[Run]) -> Option<Proposal> {
    let newest = runs.first()?;
    let task = cut(&newest.task, MOST_TASK);
    let korean = is_korean(&task);
    let proposal = |text, kind, reason, what: &str| Proposal {
        text,
        tier: MemoryTier::Procedural,
        kind,
        tags: vec!["episodes".into()],
        reason,
        origin: format!("{what}:{key}"),
    };
    if newest.success {
        let steps = way(newest);
        if steps.is_empty() || runs.iter().filter(|run| run.success).count() < 2 {
            return None;
        }
        let steps = steps.join(" → ");
        let text = if korean {
            format!("‘{task}’ 작업은 {steps} 순서로 하면 됩니다.")
        } else {
            format!("The task “{task}” works in this order: {steps}.")
        };
        return Some(proposal(
            text,
            MemoryKind::Skill,
            "episodes_succeeded",
            "way",
        ));
    }
    let cause = newest.cause.as_deref().filter(|cause| !cause.is_empty())?;
    let same = runs
        .iter()
        .take_while(|run| !run.success)
        .filter(|run| run.cause.as_deref() == Some(cause))
        .count();
    if same < 2 {
        return None;
    }
    let cause = cut(cause, MOST_CAUSE);
    let text = if korean {
        format!("‘{task}’ 작업은 같은 이유로 거듭 실패했습니다: {cause}")
    } else {
        format!("The task “{task}” failed again and again for one reason: {cause}")
    };
    Some(proposal(
        text,
        MemoryKind::Observation,
        "episodes_failed",
        "trouble",
    ))
}

/// Notes that came up in more than one conversation.
fn shared_notes(conn: &Connection) -> HarnessResult<Vec<Proposal>> {
    let rows = query_rows(
        conn,
        "WHERE tier = 'working' AND superseded_by IS NULL AND quarantined = 0 AND token_key != ''
         ORDER BY created_ms DESC, id",
        [],
    )?;
    let mut groups: BTreeMap<String, (BTreeSet<String>, MemoryRecord)> = BTreeMap::new();
    for row in rows {
        let session = row.record.session.as_ref().map(ToString::to_string);
        groups
            .entry(row.token_key)
            .or_insert_with(|| (BTreeSet::new(), row.record))
            .0
            .extend(session);
    }
    Ok(groups
        .into_iter()
        .filter(|(_, (sessions, _))| sessions.len() > 1)
        .map(|(key, (_, record))| Proposal {
            text: record.text,
            tier: MemoryTier::Semantic,
            kind: record.kind,
            tags: record.tags,
            reason: "notes_repeated",
            origin: format!("note:{key}"),
        })
        .collect())
}

impl SqliteMemoryStore {
    /// Puts `proposal` into the reviews. `None` means that it waits there already, was decided
    /// before or says nothing new.
    pub async fn propose(&self, proposal: Proposal) -> HarnessResult<Option<MemoryId>> {
        let now = (self.clock())();
        let mut record = self.prepare(MemoryRecord {
            id: MemoryId::new(""),
            tier: proposal.tier,
            kind: proposal.kind,
            text: proposal.text,
            tags: proposal.tags,
            confidence: 0.6,
            verified: false,
            created_ms: now,
            last_used_ms: now,
            uses: 0,
            session: None,
            source_run: None,
            supersedes: None,
        })?;
        {
            let conn = self.conn();
            if review::was_rejected(
                &conn,
                &[review::text_key(&record.text), proposal.origin.clone()],
            )? || review::knows(&conn, &proposal.origin, &token_key(&record.text))?
            {
                return Ok(None);
            }
        }
        record.tags.sort();
        let id = self.remember(record).await?;
        let conn = self.conn();
        let Some(row) = row_by_id(&conn, &id)? else {
            return Ok(None);
        };
        let target = match row.conflicts.as_slice() {
            [only] => Some(only),
            _ => None,
        };
        let mut actions = Vec::new();
        review::stage(&conn, &row, target, proposal.reason, now, &mut actions)?;
        review::name_origin(&conn, &id, &proposal.origin)?;
        Ok((!actions.is_empty()).then_some(id))
    }

    /// Tidies the memory and proposes what repeated itself. Nothing becomes a verified memory.
    pub async fn consolidate_layers(&self, since_ms: u64) -> HarnessResult<ConsolidationReport> {
        let mut report = self.consolidate_now(since_ms)?;
        let proposals = {
            let conn = self.conn();
            let mut proposals = shared_notes(&conn)?;
            proposals.extend(
                runs(&conn)?
                    .iter()
                    .filter_map(|(key, runs)| lesson(key, runs)),
            );
            proposals
        };
        for proposal in proposals {
            let (tier, reason) = (proposal.tier, proposal.reason);
            if let Some(id) = self.propose(proposal).await? {
                report
                    .actions
                    .push(lattice_harness_api::memory::ConsolidationAction::Review {
                        id,
                        to: tier,
                        supersedes: None,
                        reason: reason.into(),
                    });
            }
        }
        Ok(report)
    }
}
