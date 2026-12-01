use std::collections::BTreeMap;

use lattice_harness_api::ids::MemoryId;
use lattice_harness_api::memory::{
    ConsolidationAction, ConsolidationReport, Consolidator, MemoryTier,
};
use lattice_harness_api::{BoxFuture, HarnessResult};
use rusqlite::{params, Connection};

use crate::schema::{
    delete_row, ids_json, is_long_term, query_rows, redirect_references, row_by_id, storage_error,
    tags_json, tier_str, to_i64, StoredRow,
};
use crate::store::{MemoryConfig, SqliteMemoryStore};

const WINDOW: &str = "WHERE (created_ms >= ?1 OR last_used_ms >= ?1)";

fn window(conn: &Connection, since_ms: u64, extra: &str) -> HarnessResult<Vec<StoredRow>> {
    query_rows(
        conn,
        &format!("{WINDOW} AND superseded_by IS NULL {extra} ORDER BY created_ms, id"),
        params![to_i64(since_ms)],
    )
}

fn expire(
    conn: &Connection,
    config: &MemoryConfig,
    since_ms: u64,
    actions: &mut Vec<ConsolidationAction>,
) -> HarnessResult<()> {
    let floor = f64::from(config.expire_below_confidence);
    let rows = query_rows(
        conn,
        &format!(
            "{WINDOW} AND superseded_by IS NULL AND verified = 0 AND tier != 'working' \
             AND confidence < ?2 ORDER BY created_ms, id"
        ),
        params![to_i64(since_ms), floor],
    )?;
    for row in rows {
        delete_row(conn, &row.record.id)?;
        conn.execute(
            "UPDATE memory_records SET pending_supersedes = NULL WHERE pending_supersedes = ?1",
            params![row.record.id.as_str()],
        )
        .map_err(storage_error)?;
        actions.push(ConsolidationAction::Expire { id: row.record.id });
    }
    Ok(())
}

fn merge(
    conn: &Connection,
    since_ms: u64,
    actions: &mut Vec<ConsolidationAction>,
) -> HarnessResult<()> {
    let live = query_rows(
        conn,
        "WHERE superseded_by IS NULL AND quarantined = 0 AND token_key != '' \
         ORDER BY created_ms, id",
        [],
    )?;
    let mut groups: BTreeMap<(String, Option<String>, String), Vec<StoredRow>> = BTreeMap::new();
    for row in live {
        let key = (
            tier_str(row.record.tier).to_string(),
            row.record
                .session
                .as_ref()
                .map(|session| session.to_string()),
            row.token_key.clone(),
        );
        groups.entry(key).or_default().push(row);
    }
    for (_, group) in groups {
        let in_window = group
            .iter()
            .any(|row| row.record.created_ms >= since_ms || row.record.last_used_ms >= since_ms);
        if group.len() < 2 || !in_window {
            continue;
        }
        let mut members = group.into_iter();
        let Some(keeper) = members.next() else {
            continue;
        };
        let others: Vec<StoredRow> = members.collect();
        let mut uses = keeper.record.uses;
        let mut confidence = keeper.record.confidence;
        let mut verified = keeper.record.verified;
        let mut last_used = keeper.record.last_used_ms;
        let mut tags = keeper.record.tags.clone();
        let mut ids = vec![keeper.record.id.clone()];
        for other in &others {
            uses = uses.saturating_add(other.record.uses);
            confidence = confidence.max(other.record.confidence);
            verified = verified || other.record.verified;
            last_used = last_used.max(other.record.last_used_ms);
            tags.extend(other.record.tags.iter().cloned());
            ids.push(other.record.id.clone());
        }
        tags.sort();
        tags.dedup();
        conn.execute(
            "UPDATE memory_records SET uses = ?2, confidence = ?3, verified = ?4, \
             last_used_ms = ?5, tags = ?6 WHERE id = ?1",
            params![
                keeper.record.id.as_str(),
                i64::from(uses),
                f64::from(confidence),
                i64::from(verified),
                to_i64(last_used),
                tags_json(&tags)
            ],
        )
        .map_err(storage_error)?;
        for other in &others {
            delete_row(conn, &other.record.id)?;
            redirect_references(conn, &other.record.id, &keeper.record.id)?;
        }
        actions.push(ConsolidationAction::Merge {
            ids,
            text: keeper.record.text,
        });
    }
    Ok(())
}

fn supersede(conn: &Connection, old: &MemoryId, new: &MemoryId) -> HarnessResult<()> {
    conn.execute(
        "UPDATE memory_records SET superseded_by = ?2, verified = 0 WHERE id = ?1",
        params![old.as_str(), new.as_str()],
    )
    .map_err(storage_error)?;
    conn.execute(
        "UPDATE memory_records SET verified = 1, supersedes = ?2, pending_supersedes = NULL, \
         quarantined = 0, conflicts = '[]' WHERE id = ?1",
        params![new.as_str(), old.as_str()],
    )
    .map_err(storage_error)?;
    Ok(())
}

fn quarantine(
    conn: &Connection,
    config: &MemoryConfig,
    since_ms: u64,
    actions: &mut Vec<ConsolidationAction>,
) -> HarnessResult<()> {
    for row in window(conn, since_ms, "AND quarantined = 1")? {
        let mut live_conflicts: Vec<StoredRow> = Vec::new();
        for id in &row.conflicts {
            if let Some(existing) = row_by_id(conn, id)? {
                if existing.is_live() && existing.record.id != row.record.id {
                    live_conflicts.push(existing);
                }
            }
        }
        if live_conflicts.is_empty() {
            conn.execute(
                "UPDATE memory_records SET quarantined = 0, conflicts = '[]' WHERE id = ?1",
                params![row.record.id.as_str()],
            )
            .map_err(storage_error)?;
            continue;
        }
        let reinforced = row.record.uses >= config.supersede_min_uses;
        if let [old] = live_conflicts.as_slice() {
            if reinforced && row.record.created_ms > old.record.created_ms {
                supersede(conn, &old.record.id, &row.record.id)?;
                actions.push(ConsolidationAction::Supersede {
                    old: old.record.id.clone(),
                    new_text: row.record.text.clone(),
                });
                continue;
            }
        }
        let conflict_ids: Vec<MemoryId> = live_conflicts
            .iter()
            .map(|existing| existing.record.id.clone())
            .collect();
        if conflict_ids != row.conflicts {
            conn.execute(
                "UPDATE memory_records SET conflicts = ?2 WHERE id = ?1",
                params![row.record.id.as_str(), ids_json(&conflict_ids)],
            )
            .map_err(storage_error)?;
        }
        if !row.quarantine_reported {
            conn.execute(
                "UPDATE memory_records SET quarantine_reported = 1 WHERE id = ?1",
                params![row.record.id.as_str()],
            )
            .map_err(storage_error)?;
            let reason = row
                .quarantine_reason
                .clone()
                .unwrap_or_else(|| "contradicts an existing memory".to_string());
            actions.push(ConsolidationAction::Quarantine {
                id: row.record.id.clone(),
                reason,
            });
        }
    }
    Ok(())
}

fn promote(
    conn: &Connection,
    config: &MemoryConfig,
    since_ms: u64,
    actions: &mut Vec<ConsolidationAction>,
) -> HarnessResult<()> {
    for row in window(conn, since_ms, "AND quarantined = 0 AND verified = 0")? {
        let record = &row.record;
        if !is_long_term(record.tier) {
            continue;
        }
        let eligible = record.uses >= config.promote_min_uses
            || record.confidence >= config.promote_min_confidence;
        if !eligible {
            continue;
        }
        let target = match &row.pending_supersedes {
            Some(old) => row_by_id(conn, old)?.filter(StoredRow::is_live),
            None => None,
        };
        match target {
            Some(old) if old.record.id != record.id => {
                supersede(conn, &old.record.id, &record.id)?;
                actions.push(ConsolidationAction::Promote {
                    id: record.id.clone(),
                    to: record.tier,
                });
                actions.push(ConsolidationAction::Supersede {
                    old: old.record.id,
                    new_text: record.text.clone(),
                });
            }
            _ => {
                conn.execute(
                    "UPDATE memory_records SET verified = 1, pending_supersedes = NULL \
                     WHERE id = ?1",
                    params![record.id.as_str()],
                )
                .map_err(storage_error)?;
                actions.push(ConsolidationAction::Promote {
                    id: record.id.clone(),
                    to: record.tier,
                });
            }
        }
    }
    Ok(())
}

impl SqliteMemoryStore {
    pub fn consolidate_now(&self, since_ms: u64) -> HarnessResult<ConsolidationReport> {
        let mut guard = self.conn();
        let tx = guard.transaction().map_err(storage_error)?;
        let examined = window(&tx, since_ms, "")?
            .into_iter()
            .filter(|row| row.record.tier != MemoryTier::Working)
            .count();
        let mut actions = Vec::new();
        expire(&tx, self.config(), since_ms, &mut actions)?;
        merge(&tx, since_ms, &mut actions)?;
        quarantine(&tx, self.config(), since_ms, &mut actions)?;
        promote(&tx, self.config(), since_ms, &mut actions)?;
        tx.commit().map_err(storage_error)?;
        Ok(ConsolidationReport { examined, actions })
    }
}

impl Consolidator for SqliteMemoryStore {
    fn consolidate<'a>(
        &'a self,
        since_ms: u64,
    ) -> BoxFuture<'a, HarnessResult<ConsolidationReport>> {
        Box::pin(async move { self.consolidate_now(since_ms) })
    }
}
