use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use lattice_harness_api::ids::{MemoryId, RunId, SessionId};
use lattice_harness_api::memory::{
    Contradiction, ContradictionDetector, Episode, MemoryKind, MemoryQuery, MemoryRecord,
    MemoryStore, MemoryTier,
};
use lattice_harness_api::{BoxFuture, HarnessError, HarnessResult};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

use crate::contradiction::LexicalContradictionDetector;
use crate::schema::{
    delete_row, insert_row, is_long_term, open, query_rows, row_by_id, scan_rows, storage_error,
    tags_json, tier_str, to_i64, StoredRow, DB_FILE_NAME,
};
use crate::text::{normalize, overlap, redact_secrets, reject_unstorable, token_key, token_set};

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn recall_clause(
    query: &MemoryQuery,
    min_confidence: f64,
) -> (String, Vec<rusqlite::types::Value>) {
    use rusqlite::types::Value;
    let mut values = vec![Value::Real(min_confidence)];
    let mut clause =
        String::from("WHERE superseded_by IS NULL AND quarantined = 0 AND confidence >= ?1");
    if query.verified_only {
        clause.push_str(" AND verified = 1");
    }
    if !query.tiers.is_empty() {
        let mut tiers: Vec<&str> = query.tiers.iter().map(|tier| tier_str(*tier)).collect();
        tiers.sort_unstable();
        tiers.dedup();
        let mut slots = Vec::new();
        for tier in tiers {
            values.push(Value::Text(tier.to_string()));
            slots.push(format!("?{}", values.len()));
        }
        clause.push_str(&format!(" AND tier IN ({})", slots.join(", ")));
    }
    match &query.session {
        Some(session) => {
            values.push(Value::Text(session.as_str().to_string()));
            clause.push_str(&format!(
                " AND (tier != 'working' OR session = ?{})",
                values.len()
            ));
        }
        None => clause.push_str(" AND tier != 'working'"),
    }
    (clause, values)
}

struct Ranked {
    score: f64,
    record: MemoryRecord,
}

impl Ranked {
    fn rank(&self, other: &Self) -> std::cmp::Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| other.record.last_used_ms.cmp(&self.record.last_used_ms))
            .then_with(|| other.record.created_ms.cmp(&self.record.created_ms))
            .then_with(|| self.record.id.cmp(&other.record.id))
    }
}

impl PartialEq for Ranked {
    fn eq(&self, other: &Self) -> bool {
        self.rank(other).is_eq()
    }
}

impl Eq for Ranked {}

impl PartialOrd for Ranked {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ranked {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.rank(other)
    }
}

struct TopK {
    limit: usize,
    heap: std::collections::BinaryHeap<Ranked>,
}

impl TopK {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            heap: std::collections::BinaryHeap::with_capacity(limit.min(1024).saturating_add(1)),
        }
    }

    fn offer(&mut self, score: f64, record: MemoryRecord) {
        self.heap.push(Ranked { score, record });
        if self.heap.len() > self.limit {
            self.heap.pop();
        }
    }

    fn into_sorted(self) -> Vec<MemoryRecord> {
        self.heap
            .into_sorted_vec()
            .into_iter()
            .map(|ranked| ranked.record)
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryConfig {
    pub data_dir: PathBuf,
    pub promote_min_uses: u32,
    pub promote_min_confidence: f32,
    pub supersede_min_uses: u32,
    pub expire_below_confidence: f32,
    pub neighbor_limit: usize,
}

impl MemoryConfig {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            promote_min_uses: 2,
            promote_min_confidence: 0.85,
            supersede_min_uses: 3,
            expire_below_confidence: 0.1,
            neighbor_limit: 32,
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join(DB_FILE_NAME)
    }
}

pub struct SqliteMemoryStore {
    conn: Mutex<Connection>,
    config: MemoryConfig,
    detector: Arc<dyn ContradictionDetector>,
    clock: Clock,
}

fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn derive_id(record: &MemoryRecord) -> MemoryId {
    let mut hasher = Sha256::new();
    for part in [
        tier_str(record.tier),
        record.session.as_ref().map(SessionId::as_str).unwrap_or(""),
        &normalize(&record.text),
    ] {
        hasher.update(part.as_bytes());
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let hex: String = digest[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    MemoryId::new(format!("mem-{hex}"))
}

fn union_tags(left: &[String], right: &[String]) -> Vec<String> {
    left.iter()
        .chain(right.iter())
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn lexical_score(query: &BTreeSet<String>, record: &MemoryRecord) -> Option<f64> {
    let quality = f64::from(record.confidence) * 0.1 + (1.0 + f64::from(record.uses)).ln() * 0.05;
    if query.is_empty() {
        return Some(quality);
    }
    let mut haystack = token_set(&record.text);
    for tag in &record.tags {
        haystack.extend(token_set(tag));
    }
    let shared = overlap(query, &haystack);
    if shared == 0 {
        return None;
    }
    Some(shared as f64 / query.len() as f64 + quality)
}

impl SqliteMemoryStore {
    pub fn open(config: MemoryConfig) -> HarnessResult<Self> {
        let conn = open(&config.db_path())?;
        Ok(Self {
            conn: Mutex::new(conn),
            config,
            detector: Arc::new(LexicalContradictionDetector::default()),
            clock: Arc::new(system_now_ms),
        })
    }

    pub fn open_in(data_dir: impl AsRef<Path>) -> HarnessResult<Self> {
        Self::open(MemoryConfig::new(data_dir.as_ref()))
    }

    pub fn with_detector(mut self, detector: Arc<dyn ContradictionDetector>) -> Self {
        self.detector = detector;
        self
    }

    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    pub fn config(&self) -> &MemoryConfig {
        &self.config
    }

    pub(crate) fn clock(&self) -> &Clock {
        &self.clock
    }

    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn get(&self, id: &MemoryId) -> HarnessResult<Option<MemoryRecord>> {
        Ok(row_by_id(&self.conn(), id)?.map(|row| row.record))
    }

    pub fn snapshot(&self) -> HarnessResult<Vec<StoredRow>> {
        query_rows(&self.conn(), "ORDER BY id", [])
    }

    pub fn quarantined(&self) -> HarnessResult<Vec<StoredRow>> {
        query_rows(
            &self.conn(),
            "WHERE quarantined = 1 AND superseded_by IS NULL ORDER BY created_ms, id",
            [],
        )
    }

    pub fn end_session(&self, session: &SessionId) -> HarnessResult<usize> {
        self.conn()
            .execute(
                "DELETE FROM memory_records WHERE tier = 'working' AND session = ?1",
                params![session.as_str()],
            )
            .map_err(storage_error)
    }

    pub fn episode(&self, run_id: &RunId) -> HarnessResult<Option<Episode>> {
        let conn = self.conn();
        let mut statement = conn
            .prepare(
                "SELECT session, task, success, steps, failure_signature, model, tokens, \
                 cost_usd, duration_ms FROM memory_episodes WHERE run_id = ?1",
            )
            .map_err(storage_error)?;
        let mut rows = statement
            .query(params![run_id.as_str()])
            .map_err(storage_error)?;
        let Some(row) = rows.next().map_err(storage_error)? else {
            return Ok(None);
        };
        let steps_text: String = row.get(3).map_err(storage_error)?;
        let steps = serde_json::from_str(&steps_text).map_err(|error| HarnessError::Storage {
            detail: error.to_string(),
        })?;
        Ok(Some(Episode {
            run_id: run_id.clone(),
            session: row
                .get::<_, Option<String>>(0)
                .map_err(storage_error)?
                .map(SessionId::new),
            task: row.get(1).map_err(storage_error)?,
            success: row.get::<_, i64>(2).map_err(storage_error)? != 0,
            steps,
            failure_signature: row.get(4).map_err(storage_error)?,
            model: row.get::<_, String>(5).map_err(storage_error)?.into(),
            tokens: crate::schema::to_u64(row.get(6).map_err(storage_error)?),
            cost_usd: row.get(7).map_err(storage_error)?,
            duration_ms: crate::schema::to_u64(row.get(8).map_err(storage_error)?),
        }))
    }

    fn prepare(&self, mut record: MemoryRecord) -> HarnessResult<MemoryRecord> {
        if record.text.trim().is_empty() {
            return Err(HarnessError::invalid("memory text is empty"));
        }
        reject_unstorable(&record.text)?;
        for tag in &record.tags {
            reject_unstorable(tag)?;
        }
        if !record.confidence.is_finite() {
            return Err(HarnessError::invalid("memory confidence is not finite"));
        }
        if record.tier == MemoryTier::Working && record.session.is_none() {
            return Err(HarnessError::invalid("working memory requires a session"));
        }
        record.text = redact_secrets(record.text.trim());
        record.tags = record
            .tags
            .iter()
            .map(|tag| redact_secrets(tag.trim()))
            .filter(|tag| !tag.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        record.confidence = record.confidence.clamp(0.0, 1.0);
        record.verified = false;
        record.last_used_ms = record.last_used_ms.max(record.created_ms);
        if record.id.as_str().trim().is_empty() {
            record.id = derive_id(&record);
        }
        Ok(record)
    }

    fn merge_duplicate(
        conn: &Connection,
        record: &MemoryRecord,
        norm: &str,
    ) -> HarnessResult<Option<MemoryId>> {
        let existing = query_rows(
            conn,
            "WHERE tier = ?1 AND norm_text = ?2 AND session IS ?3 AND superseded_by IS NULL \
             ORDER BY created_ms, id LIMIT 1",
            params![
                tier_str(record.tier),
                norm,
                record.session.as_ref().map(SessionId::as_str)
            ],
        )?;
        if let Some(row) = existing.into_iter().next() {
            let tags = union_tags(&row.record.tags, &record.tags);
            conn.execute(
                "UPDATE memory_records SET uses = uses + 1, last_used_ms = MAX(last_used_ms, ?2), \
                 confidence = MAX(confidence, ?3), tags = ?4 WHERE id = ?1",
                params![
                    row.record.id.as_str(),
                    to_i64(record.last_used_ms),
                    f64::from(record.confidence),
                    tags_json(&tags)
                ],
            )
            .map_err(storage_error)?;
            return Ok(Some(row.record.id));
        }
        if let Some(row) = row_by_id(conn, &record.id)? {
            if normalize(&row.record.text) != norm {
                return Err(HarnessError::invalid(format!(
                    "memory id {} already holds different text",
                    record.id
                )));
            }
        }
        Ok(None)
    }

    fn neighbors(&self, record: &MemoryRecord) -> HarnessResult<Vec<MemoryRecord>> {
        let rows = query_rows(
            &self.conn(),
            "WHERE superseded_by IS NULL AND quarantined = 0 \
             AND tier IN ('semantic', 'procedural')",
            [],
        )?;
        let wanted = token_set(&record.text);
        let mut scored: Vec<(usize, MemoryRecord)> = rows
            .into_iter()
            .map(|row| (overlap(&wanted, &token_set(&row.record.text)), row.record))
            .filter(|(shared, _)| *shared > 0)
            .collect();
        scored.sort_by(|left, right| {
            right
                .0
                .cmp(&left.0)
                .then_with(|| right.1.created_ms.cmp(&left.1.created_ms))
                .then_with(|| left.1.id.cmp(&right.1.id))
        });
        Ok(scored
            .into_iter()
            .take(self.config.neighbor_limit)
            .map(|(_, record)| record)
            .collect())
    }

    fn insert_new(
        &self,
        mut record: MemoryRecord,
        norm: &str,
        contradictions: Vec<Contradiction>,
    ) -> HarnessResult<MemoryId> {
        let conn = self.conn();
        if let Some(id) = Self::merge_duplicate(&conn, &record, norm)? {
            return Ok(id);
        }
        let requested = record.supersedes.take();
        let quarantined = !contradictions.is_empty();
        let mut conflicts: Vec<MemoryId> = Vec::new();
        for contradiction in &contradictions {
            if !conflicts.contains(&contradiction.existing) {
                conflicts.push(contradiction.existing.clone());
            }
        }
        let reason = quarantined.then(|| {
            contradictions
                .iter()
                .map(|contradiction| contradiction.explanation.clone())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
                .join("; ")
        });
        let pending = if quarantined {
            None
        } else {
            requested.filter(|target| target != &record.id)
        };
        let row = StoredRow {
            token_key: token_key(&record.text),
            record,
            pending_supersedes: pending,
            superseded_by: None,
            quarantined,
            quarantine_reason: reason,
            quarantine_reported: false,
            conflicts,
        };
        insert_row(&conn, &row, norm)?;
        Ok(row.record.id)
    }

    fn store_episode(&self, episode: Episode) -> HarnessResult<()> {
        if episode.run_id.as_str().trim().is_empty() {
            return Err(HarnessError::invalid("episode run id is empty"));
        }
        reject_unstorable(&episode.task)?;
        let mut episode = episode;
        episode.task = redact_secrets(&episode.task);
        for step in &mut episode.steps {
            reject_unstorable(&step.action)?;
            reject_unstorable(&step.outcome)?;
            step.action = redact_secrets(&step.action);
            step.outcome = redact_secrets(&step.outcome);
        }
        episode.failure_signature = episode.failure_signature.as_deref().map(redact_secrets);
        let now = (self.clock)();
        let outcome = match (&episode.success, &episode.failure_signature) {
            (true, _) => "succeeded".to_string(),
            (false, Some(signature)) => format!("failed ({signature})"),
            (false, None) => "failed".to_string(),
        };
        let text = format!(
            "task: {} | outcome: {} | steps: {}",
            episode.task,
            outcome,
            episode.steps.len()
        );
        let id = MemoryId::new(format!("episode-{}", episode.run_id));
        let record = MemoryRecord {
            id: id.clone(),
            tier: MemoryTier::Episodic,
            kind: MemoryKind::Trajectory,
            tags: vec![
                "episode".to_string(),
                if episode.success {
                    "success"
                } else {
                    "failure"
                }
                .to_string(),
                episode.model.as_str().to_string(),
            ],
            text,
            confidence: 1.0,
            verified: false,
            created_ms: now,
            last_used_ms: now,
            uses: 0,
            session: episode.session.clone(),
            source_run: Some(episode.run_id.clone()),
            supersedes: None,
        };
        let steps = serde_json::to_string(&episode.steps).map_err(|error| {
            HarnessError::internal(format!("episode steps not serialisable: {error}"))
        })?;
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(storage_error)?;
        tx.execute(
            "INSERT OR REPLACE INTO memory_episodes (run_id, memory_id, session, task, success, \
             steps, failure_signature, model, tokens, cost_usd, duration_ms, recorded_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                episode.run_id.as_str(),
                id.as_str(),
                episode.session.as_ref().map(SessionId::as_str),
                episode.task,
                i64::from(episode.success),
                steps,
                episode.failure_signature,
                episode.model.as_str(),
                to_i64(episode.tokens),
                episode.cost_usd,
                to_i64(episode.duration_ms),
                to_i64(now),
            ],
        )
        .map_err(storage_error)?;
        delete_row(&tx, &id)?;
        let norm = normalize(&record.text);
        let row = StoredRow {
            token_key: token_key(&record.text),
            record,
            pending_supersedes: None,
            superseded_by: None,
            quarantined: false,
            quarantine_reason: None,
            quarantine_reported: false,
            conflicts: Vec::new(),
        };
        insert_row(&tx, &row, &norm)?;
        tx.commit().map_err(storage_error)
    }

    fn recall_now(&self, query: MemoryQuery) -> HarnessResult<Vec<MemoryRecord>> {
        if query.top_k == 0 {
            return Ok(Vec::new());
        }
        let min_confidence = if query.min_confidence.is_finite() {
            f64::from(query.min_confidence)
        } else {
            0.0
        };
        let (clause, values) = recall_clause(&query, min_confidence);
        let wanted = token_set(&query.text);
        let mut best = TopK::new(query.top_k);
        scan_rows(
            &self.conn(),
            &clause,
            rusqlite::params_from_iter(values.iter()),
            |row| {
                if let Some(score) = lexical_score(&wanted, &row.record) {
                    best.offer(score, row.record);
                }
            },
        )?;
        Ok(best.into_sorted())
    }

    fn touch_now(&self, ids: Vec<MemoryId>) -> HarnessResult<()> {
        let now = (self.clock)();
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(storage_error)?;
        let mut missing = Vec::new();
        for id in &ids {
            let changed = tx
                .execute(
                    "UPDATE memory_records SET uses = uses + 1, \
                     last_used_ms = MAX(last_used_ms, ?2) WHERE id = ?1",
                    params![id.as_str(), to_i64(now)],
                )
                .map_err(storage_error)?;
            if changed == 0 {
                missing.push(id.to_string());
            }
        }
        tx.commit().map_err(storage_error)?;
        if missing.is_empty() {
            Ok(())
        } else {
            Err(HarnessError::not_found(format!(
                "memory records {}",
                missing.join(", ")
            )))
        }
    }

    fn forget_now(&self, id: &MemoryId) -> HarnessResult<()> {
        let mut conn = self.conn();
        let tx = conn.transaction().map_err(storage_error)?;
        let removed = delete_row(&tx, id)?;
        tx.execute(
            "DELETE FROM memory_episodes WHERE memory_id = ?1",
            params![id.as_str()],
        )
        .map_err(storage_error)?;
        tx.execute(
            "UPDATE memory_records SET pending_supersedes = NULL WHERE pending_supersedes = ?1",
            params![id.as_str()],
        )
        .map_err(storage_error)?;
        crate::review::clear_target(&tx, id)?;
        tx.commit().map_err(storage_error)?;
        if removed == 0 {
            return Err(HarnessError::not_found(format!("memory record {id}")));
        }
        Ok(())
    }
}

impl MemoryStore for SqliteMemoryStore {
    fn recall<'a>(&'a self, query: MemoryQuery) -> BoxFuture<'a, HarnessResult<Vec<MemoryRecord>>> {
        Box::pin(async move { self.recall_now(query) })
    }

    fn remember<'a>(&'a self, record: MemoryRecord) -> BoxFuture<'a, HarnessResult<MemoryId>> {
        Box::pin(async move {
            let record = self.prepare(record)?;
            let norm = normalize(&record.text);
            if let Some(id) = Self::merge_duplicate(&self.conn(), &record, &norm)? {
                return Ok(id);
            }
            let contradictions = if is_long_term(record.tier) {
                let neighbors = self.neighbors(&record)?;
                if neighbors.is_empty() {
                    Vec::new()
                } else {
                    self.detector.detect(&record, neighbors).await?
                }
            } else {
                Vec::new()
            };
            self.insert_new(record, &norm, contradictions)
        })
    }

    fn record_episode<'a>(&'a self, episode: Episode) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { self.store_episode(episode) })
    }

    fn forget<'a>(&'a self, id: &'a MemoryId) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { self.forget_now(id) })
    }

    fn touch<'a>(&'a self, ids: Vec<MemoryId>) -> BoxFuture<'a, HarnessResult<()>> {
        Box::pin(async move { self.touch_now(ids) })
    }
}
