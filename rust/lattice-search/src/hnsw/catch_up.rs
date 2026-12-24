//! Brings one cached graph up to date without holding it for longer than a few inserts.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use lattice_graph_store::read_epoch;
use lattice_store_api::epoch::GraphEpoch;
use rusqlite::{Connection, OpenFlags};

use super::cache::{Entry, GraphKey};
use super::{
    bump, decode_f32_blob, state_token, store_snapshot, watermark_with_tail, CachedGraph,
    Watermark, INCREMENTAL_SYNCS, SYNCS,
};

const ROWS_PER_HOLD: usize = 16;
const MAX_ROUNDS: usize = 4;

type Row = (String, String, Vec<f32>);

/// An entry whose graph only its holder rebuilds or brings forward.
pub(super) struct Running(Arc<Entry>);

impl Running {
    /// Wraps an entry whose `catching_up` flag the caller has just raised.
    pub(super) fn new(entry: Arc<Entry>) -> Self {
        Self(entry)
    }
}

impl std::ops::Deref for Running {
    type Target = Entry;

    fn deref(&self) -> &Entry {
        &self.0
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.catching_up.store(false, Ordering::Release);
    }
}

/// Starts a catch-up of `entry` unless one is already running.
pub(super) fn start(key: GraphKey, entry: Arc<Entry>) {
    if entry.catching_up.swap(true, Ordering::AcqRel) {
        return;
    }
    let running = Running::new(entry);
    let spawned = lattice_base::resource::tasks::spawn_thread(
        "search.ann_catch_up",
        lattice_base::resource::WorkClass::Background,
        move || {
            for _ in 0..MAX_ROUNDS {
                match round(&key, &running) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => {
                        bump(&super::CATCH_UP_FAILURES);
                        break;
                    }
                }
            }
        },
    );
    if spawned.is_err() {
        bump(&super::CATCH_UP_FAILURES);
    }
}

struct Plan {
    epoch: Option<GraphEpoch>,
    watermark: Watermark,
    tail_rowid: i64,
    after: Option<(String, i64)>,
}

/// Applies one consistent view of the store. Returns whether the store moved on meanwhile.
fn round(key: &GraphKey, entry: &Entry) -> Result<bool, String> {
    let (path, model_id, dim) = key;
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| error.to_string())?;
    let read = conn
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    let epoch = read_epoch(&read).map_err(|error| error.to_string())?;
    let (watermark, tail_rowid) =
        watermark_with_tail(&read, model_id, *dim).map_err(|error| error.to_string())?;
    let after = match entry.read().as_ref() {
        None => return Ok(false),
        Some(cached) if is_newer(cached, epoch) => return Ok(false),
        Some(cached) => cached
            .watermark
            .as_ref()
            .filter(|_| same_lineage(cached, epoch))
            .filter(|(_, since, _)| *since <= watermark.1)
            .map(|(_, since, _)| (since.clone(), cached.tail_rowid)),
    };
    let plan = Plan {
        epoch,
        watermark,
        tail_rowid,
        after,
    };
    bump(if plan.after.is_some() {
        &INCREMENTAL_SYNCS
    } else {
        &SYNCS
    });
    let mut applied = apply_rows(&read, key, entry, plan.after.as_ref())?;
    if live_rows(entry) != Some(plan.watermark.0) {
        applied += drop_deleted(&read, key, entry)?;
        if live_rows(entry) != Some(plan.watermark.0) {
            applied += apply_rows(&read, key, entry, None)?;
        }
    }
    settle(key, entry, plan, applied);
    drop(read);
    let latest = read_epoch(&conn).map_err(|error| error.to_string())?;
    Ok(latest != epoch)
}

fn same_lineage(cached: &CachedGraph, epoch: Option<GraphEpoch>) -> bool {
    cached.applied.map(|applied| applied.lineage) == epoch.map(|epoch| epoch.lineage)
}

fn is_newer(cached: &CachedGraph, epoch: Option<GraphEpoch>) -> bool {
    match (cached.applied, epoch) {
        (Some(applied), Some(epoch)) => applied.lineage == epoch.lineage && applied.seq > epoch.seq,
        _ => false,
    }
}

fn live_rows(entry: &Entry) -> Option<i64> {
    entry
        .read()
        .as_ref()
        .and_then(|cached| i64::try_from(cached.graph.active_len()).ok())
}

fn apply_rows(
    read: &Connection,
    (_, model_id, dim): &GraphKey,
    entry: &Entry,
    after: Option<&(String, i64)>,
) -> Result<usize, String> {
    let (since, tail) = after.map_or(("", i64::MIN), |(since, tail)| (since.as_str(), *tail));
    let mut statement = read
        .prepare(
            "SELECT item_id, COALESCE(text_hash, ''), embedding
             FROM vector_embeddings
             WHERE embedding_model=?1 AND embedding_dim=?2 AND (indexed_at >= ?3 OR rowid > ?4)
             ORDER BY indexed_at ASC, item_id ASC",
        )
        .map_err(|error| error.to_string())?;
    let mut rows = statement
        .query(rusqlite::params![model_id, *dim as i64, since, tail])
        .map_err(|error| error.to_string())?;
    let mut held: Vec<Row> = Vec::with_capacity(ROWS_PER_HOLD);
    let mut inserted = 0;
    while let Some(row) = rows.next().map_err(|error| error.to_string())? {
        let blob: Vec<u8> = row.get(2).map_err(|error| error.to_string())?;
        if let Some(vector) = decode_f32_blob(&blob, *dim) {
            held.push((
                row.get(0).map_err(|error| error.to_string())?,
                row.get(1).map_err(|error| error.to_string())?,
                vector,
            ));
        }
        if held.len() == ROWS_PER_HOLD {
            inserted += insert(entry, &mut held)?;
        }
    }
    Ok(inserted + insert(entry, &mut held)?)
}

fn insert(entry: &Entry, held: &mut Vec<Row>) -> Result<usize, String> {
    let before;
    let after;
    {
        let mut slot = entry.write();
        let cached = slot
            .as_mut()
            .ok_or("the graph was dropped during its catch-up")?;
        before = cached.graph.slot_count();
        for (id, hash, vector) in held.drain(..) {
            cached.graph.upsert(id, hash, &vector);
        }
        after = cached.graph.slot_count();
    }
    entry.give_way();
    Ok(after.saturating_sub(before))
}

fn drop_deleted(
    read: &Connection,
    (_, model_id, dim): &GraphKey,
    entry: &Entry,
) -> Result<usize, String> {
    let present = read
        .prepare(
            "SELECT item_id FROM vector_embeddings WHERE embedding_model=?1 AND embedding_dim=?2",
        )
        .and_then(|mut statement| {
            statement
                .query_map(rusqlite::params![model_id, *dim as i64], |row| row.get(0))?
                .collect::<Result<std::collections::HashSet<String>, _>>()
        })
        .map_err(|error| error.to_string())?;
    let mut slot = entry.write();
    let Some(cached) = slot.as_mut() else {
        return Ok(0);
    };
    let live = cached.graph.active_len();
    cached.graph.remove_missing(&present);
    Ok(live.saturating_sub(cached.graph.active_len()))
}

fn settle((path, model_id, _): &GraphKey, entry: &Entry, plan: Plan, applied: usize) {
    let mut slot = entry.write();
    let Some(cached) = slot.as_mut() else {
        return;
    };
    if is_newer(cached, plan.epoch) {
        return;
    }
    let token = state_token(&plan.watermark, plan.epoch.as_ref());
    cached.watermark = Some(plan.watermark);
    cached.tail_rowid = plan.tail_rowid;
    cached.applied = plan.epoch;
    cached.version = None;
    cached.restored_watermark = None;
    cached.dirty = cached.dirty.saturating_add(applied);
    let unsaved = cached.dirty;
    let due = unsaved >= 512.max(cached.graph.active_len().div_ceil(50));
    entry
        .bytes
        .store(cached.graph.heap_bytes(), Ordering::Relaxed);
    drop(slot);
    let saved = due
        && entry
            .read()
            .as_ref()
            .is_some_and(|cached| store_snapshot(path, model_id, cached, &token));
    if let Some(cached) = entry.write().as_mut().filter(|_| saved) {
        cached.dirty = cached.dirty.saturating_sub(unsaved);
    }
}
