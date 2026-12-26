//! The single task that checkpoints the write-ahead log of a store.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::{open_read_write, CoreError, Store};

/// A log below this size is left alone while the store is in use.
pub const PASSIVE_LOG_BYTES: u64 = 4 * 1024 * 1024;

/// A log above this size is emptied even while the store is in use.
pub const FULL_LOG_BYTES: u64 = 64 * 1024 * 1024;

/// How long a checkpoint waits for readers and writers to step aside.
pub const CHECKPOINT_WAIT: Duration = Duration::from_millis(250);

/// Longest time one vacuum slice may keep writers waiting.
pub const VACUUM_SLICE: Duration = Duration::from_millis(20);
const VACUUM_PAGES: u32 = 256;
/// Free pages that stay in the file, because the next writes need them again.
const SPARE_PAGES: u64 = 1024;
const INCREMENTAL: i64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkpoint {
    /// Copies what it can without making anyone wait.
    Passive,
    /// Copies everything and empties the log.
    Truncate,
}

/// What the user is having the machine do right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Demand {
    /// Safety, realtime or interactive work is running.
    Interactive,
    /// Only work that nobody is waiting for is running.
    Background,
    /// Nothing is running.
    Idle,
}

/// Which checkpoint a log of `log_bytes` calls for.
pub fn due(log_bytes: u64, demand: Demand) -> Option<Checkpoint> {
    if log_bytes == 0 {
        return None;
    }
    if log_bytes > FULL_LOG_BYTES || demand == Demand::Idle {
        return Some(Checkpoint::Truncate);
    }
    (log_bytes > PASSIVE_LOG_BYTES && demand == Demand::Background).then_some(Checkpoint::Passive)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointReport {
    pub kind: Checkpoint,
    /// False when a reader or writer kept part of the log in use.
    pub complete: bool,
    /// Pages that were left to copy while writers had to wait.
    pub pages_behind_writers: u64,
    pub log_bytes_before: u64,
    pub log_bytes_after: u64,
}

fn log_path(database: &Path) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push("-wal");
    PathBuf::from(name)
}

fn run_checkpoint(conn: &rusqlite::Connection, mode: &str) -> Result<(i64, i64, i64), CoreError> {
    let row = conn.query_row(&format!("PRAGMA wal_checkpoint({mode})"), [], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    Ok(row)
}

impl Store {
    pub fn log_bytes(&self) -> u64 {
        std::fs::metadata(log_path(self.path())).map_or(0, |meta| meta.len())
    }

    /// Stops the writers from checkpointing after their own commits. Call it
    /// only while a maintenance task runs, or the log grows without a limit.
    pub fn take_over_checkpoints(&self) {
        self.writers
            .checkpoints_elsewhere
            .store(true, Ordering::Release);
        self.writers.discard_idle();
        self.bump_generation();
    }

    /// Hands checkpoints back to the writers.
    pub fn release_checkpoints(&self) {
        self.writers
            .checkpoints_elsewhere
            .store(false, Ordering::Release);
        self.writers.discard_idle();
        self.bump_generation();
    }

    /// Waits until a commit leaves the log above [`FULL_LOG_BYTES`].
    pub async fn log_full(&self) {
        self.log_full.notified().await;
    }

    pub(super) fn watch_log_size(&self) {
        if self.writers.checkpoints_elsewhere.load(Ordering::Acquire)
            && self.log_bytes() > FULL_LOG_BYTES
        {
            self.log_full.notify_one();
        }
    }

    /// Runs the checkpoint that the log calls for, if any.
    pub fn checkpoint_if_due(&self, demand: Demand) -> Result<Option<CheckpointReport>, CoreError> {
        due(self.log_bytes(), demand)
            .map(|kind| self.checkpoint(kind))
            .transpose()
    }

    /// Gives free pages back to the file system for one [`VACUUM_SLICE`] and returns how many
    /// are still to give back. A database that an older version created keeps its free pages.
    pub fn vacuum_slice(&self) -> Result<u64, CoreError> {
        let _guard = self.maintenance.read().map_err(|_| super::poisoned())?;
        let conn = open_read_write(self.path())?;
        conn.busy_timeout(CHECKPOINT_WAIT)?;
        let mode: i64 = conn.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
        if mode != INCREMENTAL {
            return Ok(0);
        }
        let started = Instant::now();
        loop {
            let free: i64 = conn.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
            let left = u64::try_from(free).unwrap_or(0).saturating_sub(SPARE_PAGES);
            if left == 0 || started.elapsed() >= VACUUM_SLICE {
                return Ok(left);
            }
            let pages = left.min(u64::from(VACUUM_PAGES));
            // WHY: SQLite frees one page for each row that is read, so every row has to be read.
            let mut freed = conn.prepare(&format!("PRAGMA incremental_vacuum({pages})"))?;
            let mut rows = freed.query([])?;
            while rows.next()?.is_some() {}
        }
    }

    /// Checkpoints on a connection of its own, so no pool slot is held.
    ///
    /// A truncating checkpoint holds the write lock for as long as it copies. On a busy disk that
    /// can outlast the time a writer waits, so the log is copied without the lock first and only
    /// what arrived meanwhile is copied with it.
    pub fn checkpoint(&self, kind: Checkpoint) -> Result<CheckpointReport, CoreError> {
        let _guard = self.maintenance.read().map_err(|_| super::poisoned())?;
        let log_bytes_before = self.log_bytes();
        let conn = open_read_write(self.path())?;
        conn.busy_timeout(CHECKPOINT_WAIT)?;
        let (mut busy, mut frames, mut copied) = run_checkpoint(&conn, "PASSIVE")?;
        let mut pages_behind_writers = 0;
        if kind == Checkpoint::Truncate {
            pages_behind_writers = u64::try_from(frames.saturating_sub(copied)).unwrap_or(0);
            (busy, frames, copied) = run_checkpoint(&conn, "TRUNCATE")?;
        }
        Ok(CheckpointReport {
            kind,
            complete: busy == 0 && frames == copied,
            pages_behind_writers,
            log_bytes_before,
            log_bytes_after: self.log_bytes(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn store() -> (tempfile::TempDir, Arc<Store>) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("graph.sqlite")).unwrap();
        store
            .with_write_conn(|conn| {
                Ok(conn.execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, body BLOB)")?)
            })
            .unwrap();
        (dir, Arc::new(store))
    }

    fn fill(store: &Store, mebibytes: usize) {
        store
            .with_write_txn(|txn| {
                for _ in 0..mebibytes {
                    txn.execute("INSERT INTO t(body) VALUES (zeroblob(1048576))", [])?;
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_small_log_waits_until_nothing_is_running() {
        let small = PASSIVE_LOG_BYTES;
        assert_eq!(due(0, Demand::Idle), None);
        assert_eq!(due(small, Demand::Idle), Some(Checkpoint::Truncate));
        assert_eq!(due(small, Demand::Background), None);
        assert_eq!(
            due(small + 1, Demand::Background),
            Some(Checkpoint::Passive)
        );
        assert_eq!(due(small + 1, Demand::Interactive), None);
        assert_eq!(due(FULL_LOG_BYTES, Demand::Interactive), None);
        assert_eq!(
            due(FULL_LOG_BYTES + 1, Demand::Interactive),
            Some(Checkpoint::Truncate)
        );
    }

    #[test]
    fn writers_stop_checkpointing_once_a_task_has_taken_over() {
        let (_dir, store) = store();
        store.take_over_checkpoints();
        for _ in 0..3 {
            fill(&store, 5);
        }
        assert!(store.log_bytes() > 15 * 1024 * 1024);
        assert_eq!(
            store.checkpoint_if_due(Demand::Interactive).unwrap(),
            None,
            "a user at work is not made to wait"
        );
        let passive = store
            .checkpoint_if_due(Demand::Background)
            .unwrap()
            .unwrap();
        assert_eq!(passive.kind, Checkpoint::Passive);
        assert!(passive.complete);
        let emptied = store.checkpoint_if_due(Demand::Idle).unwrap().unwrap();
        assert_eq!(emptied.kind, Checkpoint::Truncate);
        assert!(emptied.complete);
        assert_eq!(emptied.log_bytes_after, 0);
        let rows: i64 = store
            .with_read_conn(|conn| {
                Ok(conn.query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(rows, 15);
    }

    #[test]
    fn a_reader_that_holds_the_log_delays_a_checkpoint_only_briefly() {
        let (_dir, store) = store();
        store.take_over_checkpoints();
        fill(&store, 1);
        let reader = store.readers().checkout().unwrap();
        reader.execute_batch("BEGIN").unwrap();
        let _: i64 = reader
            .query_row("SELECT COUNT(*) FROM t", [], |row| row.get(0))
            .unwrap();
        fill(&store, 1);
        let started = std::time::Instant::now();
        let report = store.checkpoint(Checkpoint::Truncate).unwrap();
        assert!(!report.complete);
        assert!(report.pages_behind_writers > 0);
        assert!(started.elapsed() < Duration::from_secs(2));
        reader.execute_batch("COMMIT").unwrap();
        assert!(store.checkpoint(Checkpoint::Truncate).unwrap().complete);
    }

    #[tokio::test]
    async fn a_commit_that_overfills_the_log_wakes_the_maintenance_task() {
        let (_dir, store) = store();
        store.take_over_checkpoints();
        let writer = Arc::clone(&store);
        tokio::task::spawn_blocking(move || fill(&writer, 66))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), store.log_full())
            .await
            .expect("the task must hear about a full log");
        let report = store
            .checkpoint_if_due(Demand::Interactive)
            .unwrap()
            .unwrap();
        assert_eq!(report.log_bytes_after, 0);
        assert_eq!(
            report.pages_behind_writers, 0,
            "a full log must be copied before writers have to wait"
        );
    }

    #[test]
    fn writers_checkpoint_for_themselves_again_after_a_release() {
        let (_dir, store) = store();
        store.take_over_checkpoints();
        fill(&store, 5);
        store.release_checkpoints();
        fill(&store, 5);
        let pages: i64 = store
            .with_write_conn(|conn| {
                Ok(conn.query_row("PRAGMA wal_autocheckpoint", [], |row| row.get(0))?)
            })
            .unwrap();
        assert!(pages > 0);
    }

    #[test]
    fn free_pages_go_back_in_slices_and_a_spare_part_stays() {
        let (_dir, store) = store();
        fill(&store, 24);
        store
            .with_write_txn(|txn| Ok(txn.execute("DELETE FROM t", [])?))
            .unwrap();
        let size = |store: &Store| {
            store.checkpoint(Checkpoint::Truncate).unwrap();
            std::fs::metadata(store.path()).unwrap().len()
        };
        let before = size(&store);
        let mut slices = 0;
        while store.vacuum_slice().unwrap() > 0 {
            slices += 1;
            assert!(slices < 100, "a slice frees many pages");
        }
        let after = size(&store);
        assert!(before > 20 * 1024 * 1024, "{before}");
        assert!(after <= (SPARE_PAGES + 64) * 4096, "{after}");
    }
}
