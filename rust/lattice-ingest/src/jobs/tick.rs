use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lattice_base::store::CoreError;
use lattice_base::store::{open_read_only, Store};
use lattice_egress::Client;
use lattice_knowledge::graph_write::types::IngestContentRequest;
use lattice_knowledge::graph_write::GraphWriter;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

use crate::jobs::config::{SchedulerConfig, RESUME_SCAN_LIMIT};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DrainOutcome {
    pub claimed: u64,
    pub indexed: u64,
    pub retried: u64,
    pub failed: u64,
    pub detail: Option<String>,
}

impl DrainOutcome {
    pub fn from_json(value: &Value) -> Self {
        Self {
            claimed: number(value, "claimed"),
            indexed: number(value, "indexed"),
            retried: number(value, "retried"),
            failed: number(value, "failed"),
            detail: value
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_string),
        }
    }

    pub fn did_work(&self) -> bool {
        self.claimed > 0
    }

    pub fn absorb(&mut self, other: Self) {
        self.claimed += other.claimed;
        self.indexed += other.indexed;
        self.retried += other.retried;
        self.failed += other.failed;
        if self.detail.is_none() {
            self.detail = other.detail;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JobView {
    pub job_id: String,
    pub status: String,
    pub total: u64,
    pub processed: u64,
}

impl JobView {
    pub fn from_json(value: &Value) -> Option<Self> {
        let job_id = value.get("job_id").and_then(Value::as_str)?.to_string();
        if job_id.is_empty() {
            return None;
        }
        Some(Self {
            job_id,
            status: value
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            total: number(value, "total"),
            processed: number(value, "processed"),
        })
    }

    pub fn remaining(&self) -> u64 {
        self.total.saturating_sub(self.processed)
    }

    pub fn is_resumable(&self) -> bool {
        matches!(self.status.as_str(), "partial" | "failed")
            && self.remaining() > 0
            && is_url_safe(&self.job_id)
    }
}

fn is_url_safe(job_id: &str) -> bool {
    !job_id.is_empty()
        && job_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

pub fn pick_resumable<'a>(
    jobs: &'a [JobView],
    progress: &HashMap<String, u64>,
) -> Option<&'a JobView> {
    jobs.iter().rev().find(|job| {
        job.is_resumable()
            && progress
                .get(&job.job_id)
                .is_none_or(|last| job.processed > *last)
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResumeOutcome {
    pub job_id: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TickReport {
    pub at_ms: u64,
    pub ok: bool,
    pub drain: Option<DrainOutcome>,
    pub resumed: Vec<ResumeOutcome>,
    pub error: Option<String>,
    pub resume_error: Option<String>,
    pub duration_ms: u64,
}

impl TickReport {
    pub fn started() -> Self {
        Self {
            at_ms: now_ms(),
            ok: false,
            drain: None,
            resumed: Vec::new(),
            error: None,
            resume_error: None,
            duration_ms: 0,
        }
    }
}

pub async fn drain(client: &Client, config: &SchedulerConfig) -> Result<DrainOutcome, String> {
    drain_with_limit(client, config, config.drain_limit).await
}

pub async fn drain_with_limit(
    client: &Client,
    config: &SchedulerConfig,
    limit: u32,
) -> Result<DrainOutcome, String> {
    let body = format!("{{\"limit\":{limit}}}");
    let value = post_json(client, config, &config.worker_url("/api/index/drain"), body).await?;
    Ok(DrainOutcome::from_json(&value))
}

pub async fn list_jobs(_client: &Client, config: &SchedulerConfig) -> Result<Vec<JobView>, String> {
    let path = config.db_path.clone();
    tokio::task::spawn_blocking(move || {
        if !path.exists() {
            return Ok(Vec::new());
        }
        let conn = open_read_only(&path).map_err(|error| error.to_string())?;
        if !has_jobs_table(&conn)? {
            return Ok(Vec::new());
        }
        let mut stmt = conn
            .prepare(
                "SELECT job_id, COALESCE(status,''), COALESCE(total,0), COALESCE(processed,0)
             FROM ingestion_jobs ORDER BY created_at DESC, job_id DESC LIMIT ?1",
            )
            .map_err(|error| error.to_string())?;
        let rows = stmt
            .query_map([RESUME_SCAN_LIMIT], |row| {
                Ok(JobView {
                    job_id: row.get(0)?,
                    status: row.get(1)?,
                    total: row.get::<_, i64>(2)?.max(0) as u64,
                    processed: row.get::<_, i64>(3)?.max(0) as u64,
                })
            })
            .map_err(|error| error.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

pub async fn resume(
    _client: &Client,
    config: &SchedulerConfig,
    job_id: &str,
) -> Result<String, String> {
    let db_path = config.db_path.clone();
    let job_id = job_id.to_owned();
    tokio::task::spawn_blocking(move || resume_from_store(&db_path, &job_id))
        .await
        .map_err(|error| error.to_string())?
}

fn has_jobs_table(conn: &Connection) -> Result<bool, String> {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name='ingestion_jobs'",
        [],
        |_| Ok(()),
    )
    .optional()
    .map(|row| row.is_some())
    .map_err(|error| error.to_string())
}

struct PersistedJob {
    view: JobView,
    items: String,
    done: String,
    workspace: String,
    owner: String,
}

fn load_job(conn: &Connection, id: &str) -> Result<Option<PersistedJob>, String> {
    if !has_jobs_table(conn)? {
        return Ok(None);
    }
    let mut columns = conn
        .prepare("PRAGMA table_info(ingestion_jobs)")
        .map_err(|error| error.to_string())?;
    let columns = columns
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|error| error.to_string())?
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|error| error.to_string())?;
    let workspace = if columns.contains("workspace_id") {
        "COALESCE(workspace_id,'personal')"
    } else {
        "'personal'"
    };
    let owner = if columns.contains("owner_email") {
        "COALESCE(owner_email,'')"
    } else {
        "''"
    };
    let sql = format!(
        "SELECT job_id, COALESCE(status,''), COALESCE(total,0), COALESCE(processed,0),
                COALESCE(items_json,''), COALESCE(done_indices_json,'[]'), {workspace}, {owner}
         FROM ingestion_jobs WHERE job_id=?1",
    );
    conn.query_row(&sql, [id], |row| {
        Ok(PersistedJob {
            view: JobView {
                job_id: row.get(0)?,
                status: row.get(1)?,
                total: row.get::<_, i64>(2)?.max(0) as u64,
                processed: row.get::<_, i64>(3)?.max(0) as u64,
            },
            items: row.get(4)?,
            done: row.get(5)?,
            workspace: row.get(6)?,
            owner: row.get(7)?,
        })
    })
    .optional()
    .map_err(|error| error.to_string())
}

fn resume_from_store(path: &Path, id: &str) -> Result<String, String> {
    let conn = open_read_only(path).map_err(|error| error.to_string())?;
    let Some(job) = load_job(&conn, id)? else {
        return Ok("job_not_found".into());
    };
    if !job.view.is_resumable() {
        return Ok(if job.view.status == "running" {
            "already_running"
        } else {
            "nothing_to_resume"
        }
        .into());
    }
    let items: Vec<Value> = match serde_json::from_str(&job.items) {
        Ok(items) => items,
        Err(_) => return Ok("no_replayable_items".into()),
    };
    let mut done: BTreeSet<usize> =
        serde_json::from_str(&job.done).map_err(|_| "invalid ingestion checkpoint")?;
    if items.len() as u64 != job.view.total
        || done.len() as u64 != job.view.processed
        || done.iter().any(|&index| index >= items.len())
    {
        return Ok("no_replayable_items".into());
    }
    let requests = items
        .iter()
        .enumerate()
        .filter(|(index, _)| !done.contains(index))
        .map(|(index, item)| {
            let content = item.get("content_request").unwrap_or(item).clone();
            let mut request: IngestContentRequest = serde_json::from_value(content).ok()?;
            if request.text.trim().is_empty() {
                return None;
            }
            request.owner = (!job.owner.trim().is_empty()).then(|| job.owner.clone());
            request.workspace_id = Some(job.workspace.clone());
            request.metadata.remove("owner");
            request.metadata.remove("workspace_id");
            Some((index, request))
        })
        .collect::<Option<Vec<_>>>();
    let Some(requests) = requests else {
        return Ok("no_replayable_items".into());
    };
    drop(conn);
    let store = Arc::new(Store::open(path).map_err(|error| error.to_string())?);
    let blobs = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("blobs");
    let graph = GraphWriter::open(store, blobs).map_err(|error| error.to_string())?;
    let mut checkpoint = job.done;
    let mut status = job.view.status;
    for (index, request) in requests {
        done.insert(index);
        let next = serde_json::to_string(&done).map_err(|error| error.to_string())?;
        let processed = done.len() as i64;
        let next_status = if done.len() == items.len() {
            "completed"
        } else {
            "partial"
        };
        let updated_at = graph.clock().now_iso();
        let (_, checkpoint_written) = graph
            .ingest_content_with(&request, &mut |txn, _, _, _| {
                let applied = txn.execute(
                    "UPDATE ingestion_jobs SET processed=?1, status=?2, done_indices_json=?3,
                     failed=CASE WHEN ?2='completed' THEN 0 ELSE COALESCE(failed,0) END,
                     updated_at=?4
                 WHERE job_id=?5 AND status IN ('partial','failed')
                   AND items_json=?6 AND COALESCE(done_indices_json,'[]')=?7
                   AND COALESCE(processed,0)=?8",
                    params![
                        processed,
                        next_status,
                        next,
                        updated_at,
                        id,
                        job.items,
                        checkpoint,
                        processed - 1
                    ],
                )?;
                if applied != 1 {
                    return Err(CoreError::InvalidRequest(
                        "ingestion checkpoint changed".into(),
                    ));
                }
                Ok(applied)
            })
            .map_err(|error| error.to_string())?;
        if checkpoint_written != 1 {
            return Err("ingestion item cannot be written in its recorded owner scope".into());
        }
        checkpoint = next;
        status = next_status.into();
    }
    Ok(status)
}

async fn post_json(
    client: &Client,
    config: &SchedulerConfig,
    url: &str,
    body: String,
) -> Result<Value, String> {
    let request = client
        .post(url)
        .header(lattice_egress::header::CONTENT_TYPE, "application/json")
        .timeout(config.request_timeout)
        .body(body);
    read_json(request, url).await
}

async fn read_json(request: lattice_egress::RequestBuilder, what: &str) -> Result<Value, String> {
    let response = request
        .send()
        .await
        .map_err(|err| format!("{what} failed: {err}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| format!("{what} answered {status} with an unreadable body: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "{what} answered {status}: {}",
            truncate(text.trim(), 200)
        ));
    }
    serde_json::from_str(&text).map_err(|err| format!("{what} answered malformed JSON: {err}"))
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect::<String>() + "…"
}

fn number(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_millis() as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(status: &str, total: u64, processed: u64) -> JobView {
        JobView {
            job_id: format!("job-{status}-{processed}"),
            status: status.to_string(),
            total,
            processed,
        }
    }

    #[test]
    fn the_tick_counters_are_read_verbatim() {
        let outcome = DrainOutcome::from_json(&json!({
            "claimed": 5, "indexed": 3, "retried": 1, "failed": 1,
            "detail": null, "limit": 25, "queue": {"pending": 0},
        }));

        assert_eq!(
            outcome,
            DrainOutcome {
                claimed: 5,
                indexed: 3,
                retried: 1,
                failed: 1,
                detail: None,
            }
        );
        assert!(outcome.did_work());
    }

    #[test]
    fn a_drain_with_nothing_to_do_is_still_a_successful_drain() {
        let outcome = DrainOutcome::from_json(&json!({
            "claimed": 0, "indexed": 0, "retried": 0, "failed": 0,
            "detail": "this store has no background vector queue",
        }));

        assert!(!outcome.did_work());
        assert_eq!(
            outcome.detail.as_deref(),
            Some("this store has no background vector queue")
        );
    }

    #[test]
    fn missing_counters_read_as_zero_rather_than_failing_the_tick() {
        let outcome = DrainOutcome::from_json(&json!({}));
        assert_eq!(outcome, DrainOutcome::default());
    }

    #[test]
    fn absorb_sums_counters_and_keeps_the_first_detail() {
        let mut total = DrainOutcome {
            claimed: 4,
            indexed: 3,
            retried: 1,
            failed: 0,
            detail: Some("first".into()),
        };
        total.absorb(DrainOutcome {
            claimed: 2,
            indexed: 2,
            retried: 0,
            failed: 0,
            detail: Some("second".into()),
        });
        assert_eq!(
            total,
            DrainOutcome {
                claimed: 6,
                indexed: 5,
                retried: 1,
                failed: 0,
                detail: Some("first".into()),
            }
        );
    }

    #[test]
    fn a_job_without_an_id_is_not_a_job() {
        assert!(JobView::from_json(&json!({"status": "partial"})).is_none());
        assert!(JobView::from_json(&json!({"job_id": ""})).is_none());
    }

    #[test]
    fn remaining_counts_successes_not_attempts() {
        let job = JobView::from_json(&json!({
            "job_id": "j1", "status": "partial", "total": 10, "processed": 4, "failed": 3,
        }))
        .expect("job");

        assert_eq!(job.remaining(), 6);
        assert!(job.is_resumable());
    }

    #[test]
    fn only_partial_and_failed_jobs_with_work_left_are_resumable() {
        assert!(view("partial", 10, 4).is_resumable());
        assert!(view("failed", 10, 0).is_resumable());

        assert!(!view("running", 10, 4).is_resumable());
        assert!(!view("queued", 10, 0).is_resumable());
        assert!(!view("completed", 10, 10).is_resumable());
        assert!(!view("partial", 10, 10).is_resumable());
        assert!(!view("failed", 0, 0).is_resumable());
        assert!(!view("", 5, 0).is_resumable());
    }

    #[test]
    fn an_id_that_would_rewrite_the_url_is_never_resumed() {
        for hostile in ["../../health", "a b", "a/b", "j?x=1", ""] {
            let job = JobView {
                job_id: hostile.to_string(),
                status: "partial".into(),
                total: 3,
                processed: 1,
            };
            assert!(!job.is_resumable(), "{hostile:?} must not be addressable");
        }
        assert!(JobView {
            job_id: "bg_ingest_0007".into(),
            status: "partial".into(),
            total: 3,
            processed: 1,
        }
        .is_resumable());
    }

    #[test]
    fn the_oldest_resumable_job_is_the_one_picked() {
        let jobs = vec![
            view("running", 3, 1),
            view("partial", 8, 2),
            view("failed", 4, 0),
        ];

        let chosen = pick_resumable(&jobs, &HashMap::new()).expect("a job");

        assert_eq!(chosen.status, "failed");
    }

    #[test]
    fn a_job_our_last_resume_could_not_advance_is_skipped() {
        let jobs = vec![view("partial", 8, 2)];
        let mut progress = HashMap::new();
        progress.insert(jobs[0].job_id.clone(), 2);

        assert!(pick_resumable(&jobs, &progress).is_none());

        let moved = vec![view("partial", 8, 5)];
        progress.insert(moved[0].job_id.clone(), 2);
        assert!(pick_resumable(&moved, &progress).is_some());
    }

    #[test]
    fn nothing_resumable_picks_nothing() {
        let jobs = vec![view("completed", 3, 3), view("running", 3, 1)];
        assert!(pick_resumable(&jobs, &HashMap::new()).is_none());
        assert!(pick_resumable(&[], &HashMap::new()).is_none());
    }

    #[test]
    fn a_fresh_report_is_stamped_and_empty() {
        let report = TickReport::started();

        assert!(!report.ok);
        assert!(report.drain.is_none());
        assert!(report.resumed.is_empty());
        assert!(
            report.at_ms > 1_700_000_000_000,
            "at_ms must be a real clock"
        );

        let json = serde_json::to_value(&report).expect("json");
        for key in [
            "at_ms",
            "ok",
            "drain",
            "resumed",
            "error",
            "resume_error",
            "duration_ms",
        ] {
            assert!(json.get(key).is_some(), "missing field {key}");
        }
    }

    #[test]
    fn long_worker_errors_are_truncated_before_they_reach_the_ring() {
        let long = "x".repeat(500);
        assert_eq!(truncate(&long, 200).chars().count(), 201);
        assert_eq!(truncate("short", 200), "short");
        assert_eq!(truncate("한글도 문자 단위로", 4), "한글도 …");
    }
}
