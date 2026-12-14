use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

use lattice_base::store::CoreError;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

pub(super) const CHECKPOINT_PAGE: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct JobPlan {
    pub root: String,
    pub recursive: bool,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Checkpoint {
    pub plan: JobPlan,
    pub cursor: usize,
    pub cursor_path: Option<String>,
    pub processed: i64,
}

pub(super) fn ensure_columns(conn: &rusqlite::Connection) -> Result<(), CoreError> {
    let cols: Vec<String> = conn
        .prepare("PRAGMA table_info(ingestion_jobs)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(Result::ok)
        .collect();
    for (name, ddl) in [
        (
            "plan_json",
            "ALTER TABLE ingestion_jobs ADD COLUMN plan_json TEXT",
        ),
        (
            "cursor",
            "ALTER TABLE ingestion_jobs ADD COLUMN cursor INTEGER NOT NULL DEFAULT 0",
        ),
        (
            "cursor_path",
            "ALTER TABLE ingestion_jobs ADD COLUMN cursor_path TEXT",
        ),
    ] {
        if !cols.iter().any(|col| col == name) {
            conn.execute(ddl, [])?;
        }
    }
    Ok(())
}

fn encode(plan: &JobPlan) -> Result<String, CoreError> {
    serde_json::to_string(plan).map_err(|error| CoreError::Runtime(error.to_string()))
}

pub(super) fn save_plan(
    conn: &rusqlite::Connection,
    job_id: &str,
    plan: &JobPlan,
) -> Result<(), CoreError> {
    ensure_columns(conn)?;
    conn.execute(
        "UPDATE ingestion_jobs SET plan_json = ?2, cursor = 0, cursor_path = NULL WHERE job_id = ?1",
        rusqlite::params![job_id, encode(plan)?],
    )?;
    Ok(())
}

pub(super) fn save_cursor(
    conn: &rusqlite::Connection,
    job_id: &str,
    cursor: usize,
    cursor_path: Option<&str>,
    processed: i64,
    updated_at: &str,
) -> Result<(), CoreError> {
    ensure_columns(conn)?;
    conn.execute(
        "UPDATE ingestion_jobs SET cursor = ?2, cursor_path = ?3, processed = ?4, updated_at = ?5
         WHERE job_id = ?1",
        rusqlite::params![
            job_id,
            i64::try_from(cursor).unwrap_or(i64::MAX),
            cursor_path,
            processed,
            updated_at
        ],
    )?;
    Ok(())
}

pub(super) fn mark_running(
    conn: &rusqlite::Connection,
    job_id: &str,
    updated_at: &str,
) -> Result<(), CoreError> {
    conn.execute(
        "UPDATE ingestion_jobs SET status = 'running', updated_at = ?2 WHERE job_id = ?1",
        rusqlite::params![job_id, updated_at],
    )?;
    Ok(())
}

pub(super) fn load_checkpoint(
    conn: &rusqlite::Connection,
    job_id: &str,
) -> Result<Option<Checkpoint>, CoreError> {
    ensure_columns(conn)?;
    let row: Option<(Option<String>, i64, Option<String>, i64)> = conn
        .query_row(
            "SELECT plan_json, cursor, cursor_path, processed FROM ingestion_jobs WHERE job_id = ?1",
            [job_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((Some(plan), cursor, cursor_path, processed)) = row else {
        return Ok(None);
    };
    let Ok(plan) = serde_json::from_str::<JobPlan>(&plan) else {
        return Ok(None);
    };
    Ok(Some(Checkpoint {
        plan,
        cursor: usize::try_from(cursor).unwrap_or(0),
        cursor_path,
        processed,
    }))
}

pub(super) fn resume_index(relative_paths: &[&str], checkpoint: &Checkpoint) -> usize {
    match &checkpoint.cursor_path {
        Some(path) => relative_paths
            .iter()
            .position(|candidate| candidate == path)
            .map(|index| index + 1)
            .unwrap_or(0),
        None => 0,
    }
}

#[derive(Debug, Default)]
pub(super) struct Cursor {
    done: BTreeSet<usize>,
    next: usize,
    since_checkpoint: usize,
}

impl Cursor {
    pub fn starting_at(start: usize) -> Self {
        Self {
            done: BTreeSet::new(),
            next: start,
            since_checkpoint: 0,
        }
    }

    pub fn complete(&mut self, index: usize) -> bool {
        self.done.insert(index);
        while self.done.remove(&self.next) {
            self.next += 1;
        }
        self.since_checkpoint += 1;
        if self.since_checkpoint >= CHECKPOINT_PAGE {
            self.since_checkpoint = 0;
            true
        } else {
            false
        }
    }

    pub fn position(&self) -> usize {
        self.next
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct ActiveJobs(Arc<Mutex<HashSet<String>>>);

impl ActiveJobs {
    pub fn claim(&self, job_id: &str) -> Option<ActiveJob> {
        let mut active = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        active.insert(job_id.to_string()).then(|| ActiveJob {
            jobs: self.clone(),
            job_id: job_id.to_string(),
        })
    }

    pub fn contains(&self, job_id: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .contains(job_id)
    }
}

pub(super) struct ActiveJob {
    jobs: ActiveJobs,
    job_id: String,
}

impl Drop for ActiveJob {
    fn drop(&mut self) {
        self.jobs
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .remove(&self.job_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_only_advances_over_a_contiguous_prefix_and_pages_checkpoints() {
        let mut cursor = Cursor::starting_at(3);
        assert!(!cursor.complete(5));
        assert_eq!(cursor.position(), 3);
        cursor.complete(3);
        assert_eq!(cursor.position(), 4);
        cursor.complete(4);
        assert_eq!(cursor.position(), 6);
        let mut paged = Cursor::starting_at(0);
        let flushes = (0..CHECKPOINT_PAGE * 2)
            .filter(|index| paged.complete(*index))
            .count();
        assert_eq!(flushes, 2);
    }

    #[test]
    fn resume_index_follows_the_last_completed_path_even_when_the_folder_changed() {
        let checkpoint = Checkpoint {
            plan: JobPlan {
                root: "/tmp".into(),
                recursive: true,
                owner: None,
                workspace_id: None,
            },
            cursor: 2,
            cursor_path: Some("b.md".into()),
            processed: 2,
        };
        assert_eq!(resume_index(&["a.md", "b.md", "c.md"], &checkpoint), 2);
        assert_eq!(
            resume_index(&["0.md", "a.md", "b.md", "c.md"], &checkpoint),
            3
        );
        assert_eq!(resume_index(&["a.md", "c.md"], &checkpoint), 0);
    }

    #[test]
    fn active_jobs_release_on_drop() {
        let jobs = ActiveJobs::default();
        let claim = jobs.claim("job").expect("claim");
        assert!(jobs.claim("job").is_none());
        assert!(jobs.contains("job"));
        drop(claim);
        assert!(!jobs.contains("job"));
    }
}
