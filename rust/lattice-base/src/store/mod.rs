use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

pub use spare::{spare_reader, SpareReader};

use crate::paths::{resolve_data_dir, DATA_DIR_ENV, DB_FILE_NAME};

pub const BUSY_TIMEOUT_MS: u32 = 2_000;

pub const WRITE_BUSY_TIMEOUT_MS: u32 = 5_000;

pub const DEFAULT_READER_POOL: usize = 4;

pub const DEFAULT_WRITER_POOL: usize = 1;

/// The write-ahead log is cut back to this size after a checkpoint.
pub const JOURNAL_SIZE_LIMIT: u64 = 64 * 1024 * 1024;

/// What SQLite may hold on its heap across every database of this process.
pub const PROCESS_HEAP_LIMIT: u64 = 160 * 1024 * 1024;

/// Older SQLite versions can lose committed pages when a separate connection
/// restarts the write-ahead log.
pub const MIN_SQLITE_VERSION: i32 = 3_051_003;

pub const STATIC_DIR_ENV: &str = "LATTICEAI_STATIC_DIR";

pub const WORKER_ORIGIN_ENV: &str = "LATTICEAI_WORKER_ORIGIN";

#[derive(Debug)]
pub enum CoreError {
    Sqlite(rusqlite::Error),
    DimensionMismatch {
        left: usize,
        right: usize,
    },
    InvalidRequest(String),
    Io(String),
    Runtime(String),
    /// The data folder is encrypted and nothing opened it in this process.
    Locked(String),
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Sqlite(err) => write!(f, "{err}"),
            CoreError::DimensionMismatch { left, right } => write!(
                f,
                "embedding dimension mismatch: {left} vs {right}; \
                 the vector index was built with a different model"
            ),
            CoreError::InvalidRequest(message) => f.write_str(message),
            CoreError::Io(message) => f.write_str(message),
            CoreError::Runtime(message) | CoreError::Locked(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<rusqlite::Error> for CoreError {
    fn from(err: rusqlite::Error) -> Self {
        CoreError::Sqlite(err)
    }
}

impl CoreError {
    pub fn is_missing_table(&self, table: &str) -> bool {
        match self {
            CoreError::Sqlite(err) => {
                let text = err.to_string();
                text.contains("no such table") && text.contains(table)
            }
            _ => false,
        }
    }
}

pub fn open_read_only(path: &Path) -> Result<Connection, CoreError> {
    let conn = sealed::connect(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_millis(BUSY_TIMEOUT_MS as u64))?;
    let _mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap_or_else(|_| "unknown".to_string());
    Ok(conn)
}

pub fn open_read_write(path: &Path) -> Result<Connection, CoreError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|err| {
                CoreError::Io(format!(
                    "cannot create the data directory {}: {err}",
                    parent.display()
                ))
            })?;
        }
    }
    let conn = sealed::connect(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.set_prepared_statement_cache_capacity(64);
    conn.busy_timeout(Duration::from_millis(WRITE_BUSY_TIMEOUT_MS as u64))?;
    conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;")?;
    let _mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys=ON; PRAGMA recursive_triggers=ON; \
         PRAGMA checkpoint_fullfsync=ON; PRAGMA journal_size_limit={JOURNAL_SIZE_LIMIT};"
    ))?;
    Ok(conn)
}

/// Refuses a SQLite library that is too old for a separate checkpointer.
pub fn require_sqlite_version(version: i32) -> Result<(), CoreError> {
    if version >= MIN_SQLITE_VERSION {
        return Ok(());
    }
    Err(CoreError::Runtime(format!(
        "SQLite {version} is too old for this store; version {MIN_SQLITE_VERSION} or newer is required"
    )))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqliteRole {
    Ledger,
    KnowledgeGraphWrite,
    KnowledgeGraphRead,
    DerivedIndex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteTuneOptions {
    pub role: SqliteRole,
    pub allow_mmap: bool,
}

impl SqliteTuneOptions {
    pub fn for_role(role: SqliteRole) -> Self {
        Self {
            role,
            allow_mmap: !matches!(role, SqliteRole::Ledger),
        }
    }

    pub fn cache_kib(self) -> i64 {
        match self.role {
            SqliteRole::Ledger => 8 * 1024,
            SqliteRole::KnowledgeGraphWrite
            | SqliteRole::KnowledgeGraphRead
            | SqliteRole::DerivedIndex => 16 * 1024,
        }
    }

    /// Every page that leaves this cache is decrypted again, so it is larger.
    pub fn sealed_cache_kib(self) -> i64 {
        match self.role {
            SqliteRole::Ledger => 8 * 1024,
            _ => 32 * 1024,
        }
    }

    pub fn mmap_bytes(self) -> u64 {
        if !self.allow_mmap || matches!(self.role, SqliteRole::Ledger) {
            0
        } else {
            256 * 1024 * 1024
        }
    }

    pub fn synchronous_mode(self) -> Option<&'static str> {
        match self.role {
            SqliteRole::Ledger | SqliteRole::KnowledgeGraphWrite => Some("FULL"),
            SqliteRole::DerivedIndex => Some("NORMAL"),
            SqliteRole::KnowledgeGraphRead => None,
        }
    }
}

pub fn configure_connection(conn: &Connection, opts: SqliteTuneOptions) -> Result<(), CoreError> {
    if let Some(sync_mode) = opts.synchronous_mode() {
        conn.execute_batch(&format!("PRAGMA synchronous={sync_mode};"))?;
    }
    let sealed = sealed::is_sealed(conn);
    let cache_kib = if sealed {
        opts.sealed_cache_kib()
    } else {
        opts.cache_kib()
    };
    let mmap_bytes = if sealed { 0 } else { opts.mmap_bytes() };
    conn.execute_batch(&format!(
        "PRAGMA cache_size=-{cache_kib}; PRAGMA mmap_size={mmap_bytes}; PRAGMA temp_store=MEMORY;"
    ))?;
    Ok(())
}

pub fn shrink_connection_memory(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch("PRAGMA shrink_memory;")?;
    Ok(())
}

pub fn optimize_connection(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch("PRAGMA optimize;")?;
    Ok(())
}

pub fn open_with_role(
    path: &Path,
    access: Access,
    opts: SqliteTuneOptions,
) -> Result<Connection, CoreError> {
    let conn = match access {
        Access::Read => open_read_only(path)?,
        Access::Write => open_read_write(path)?,
    };
    configure_connection(&conn, opts)?;
    Ok(conn)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

#[derive(Debug)]
struct Slot {
    conn: Connection,
    generation: u64,
}

#[derive(Debug)]
struct PoolInner {
    slots: Vec<Slot>,
    outstanding: usize,
}

#[derive(Debug)]
pub struct Pool {
    inner: Mutex<PoolInner>,
    free: Condvar,
    capacity: usize,
    access: Access,
    tune: SqliteTuneOptions,
    path: PathBuf,
    generation: Arc<AtomicU64>,
    checkpoints_elsewhere: AtomicBool,
    _use_guard: std::fs::File,
}

impl Pool {
    pub fn open(path: &Path, access: Access, capacity: usize) -> Result<Self, CoreError> {
        Self::open_with_generation(path, access, capacity, Arc::new(AtomicU64::new(0)))
    }

    pub fn open_with_role(
        path: &Path,
        access: Access,
        capacity: usize,
        tune: SqliteTuneOptions,
    ) -> Result<Self, CoreError> {
        Self::open_configured(path, access, capacity, tune, Arc::new(AtomicU64::new(0)))
    }

    fn default_tune(access: Access) -> SqliteTuneOptions {
        match access {
            Access::Read => SqliteTuneOptions::for_role(SqliteRole::KnowledgeGraphRead),
            Access::Write => SqliteTuneOptions::for_role(SqliteRole::KnowledgeGraphWrite),
        }
    }

    fn open_with_generation(
        path: &Path,
        access: Access,
        capacity: usize,
        generation: Arc<AtomicU64>,
    ) -> Result<Self, CoreError> {
        Self::open_configured(
            path,
            access,
            capacity,
            Self::default_tune(access),
            generation,
        )
    }

    fn open_configured(
        path: &Path,
        access: Access,
        capacity: usize,
        tune: SqliteTuneOptions,
        generation: Arc<AtomicU64>,
    ) -> Result<Self, CoreError> {
        if capacity == 0 {
            return Err(CoreError::InvalidRequest(
                "a connection pool needs at least one connection".into(),
            ));
        }
        if access == Access::Write {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| CoreError::Io(e.to_string()))?;
            }
        }
        let use_guard = offline::shared(path)?;
        let current = generation.load(Ordering::Acquire);
        let mut slots = Vec::with_capacity(capacity);
        for _ in 0..capacity {
            slots.push(Slot {
                conn: open_with_role(path, access, tune)?,
                generation: current,
            });
        }
        Ok(Self {
            _use_guard: use_guard,
            inner: Mutex::new(PoolInner {
                slots,
                outstanding: 0,
            }),
            free: Condvar::new(),
            capacity,
            access,
            tune,
            path: path.to_path_buf(),
            generation,
            checkpoints_elsewhere: AtomicBool::new(false),
        })
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn access(&self) -> Access {
        self.access
    }

    fn discard_idle(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.slots.clear();
        }
    }

    pub fn cache_budget_bytes(&self) -> u64 {
        let per_connection = u64::try_from(self.tune.cache_kib())
            .unwrap_or(0)
            .saturating_mul(1024);
        u64::try_from(self.capacity)
            .unwrap_or(u64::MAX)
            .saturating_mul(per_connection)
    }

    pub fn shrink_idle_memory(&self) -> usize {
        let Ok(inner) = self.inner.lock() else {
            return 0;
        };
        let mut shrunk = 0usize;
        for slot in &inner.slots {
            if shrink_connection_memory(&slot.conn).is_ok() {
                shrunk += 1;
            }
        }
        shrunk
    }

    fn open_fresh(&self) -> Result<Connection, CoreError> {
        let conn = open_with_role(&self.path, self.access, self.tune)?;
        if self.access == Access::Write && self.checkpoints_elsewhere.load(Ordering::Acquire) {
            conn.execute_batch("PRAGMA wal_autocheckpoint=0;")?;
        }
        Ok(conn)
    }

    fn take_fresh(&self, generation: u64) -> Result<PooledConnection<'_>, CoreError> {
        match self.open_fresh() {
            Ok(conn) => Ok(PooledConnection {
                pool: self,
                conn: Some(conn),
                generation,
            }),
            Err(err) => {
                if let Ok(mut inner) = self.inner.lock() {
                    inner.outstanding = inner.outstanding.saturating_sub(1);
                }
                self.free.notify_one();
                Err(err)
            }
        }
    }

    pub fn checkout(&self) -> Result<PooledConnection<'_>, CoreError> {
        let current = self.generation.load(Ordering::Acquire);
        let mut inner = self.inner.lock().map_err(|_| poisoned())?;
        loop {
            if let Some(slot) = inner.slots.pop() {
                if slot.generation == current {
                    inner.outstanding += 1;
                    return Ok(PooledConnection {
                        pool: self,
                        conn: Some(slot.conn),
                        generation: current,
                    });
                }
                inner.outstanding += 1;
                drop(inner);
                drop(slot.conn);
                return self.take_fresh(current);
            }
            if inner.outstanding < self.capacity {
                inner.outstanding += 1;
                drop(inner);
                return self.take_fresh(current);
            }
            inner = self.free.wait(inner).map_err(|_| poisoned())?;
        }
    }

    /// Takes an idle connection to `path` without waiting, unless it is the last one.
    fn spare(&self, path: &str) -> Option<(Connection, u64)> {
        let current = self.generation.load(Ordering::Acquire);
        let mut inner = self.inner.lock().ok()?;
        if inner.slots.len() < 2 {
            return None;
        }
        let position = inner
            .slots
            .iter()
            .rposition(|slot| slot.generation == current && slot.conn.path() == Some(path))?;
        let slot = inner.slots.remove(position);
        inner.outstanding += 1;
        Some((slot.conn, slot.generation))
    }
}

/// The limit belongs to the process, so a caller that lowered it keeps its own.
fn limit_process_heap(conn: &Connection) -> Result<(), CoreError> {
    let current: i64 = conn.query_row("PRAGMA soft_heap_limit", [], |row| row.get(0))?;
    if current == 0 {
        let _: i64 = conn.query_row(
            &format!("PRAGMA soft_heap_limit={PROCESS_HEAP_LIMIT}"),
            [],
            |row| row.get(0),
        )?;
    }
    Ok(())
}

fn poisoned() -> CoreError {
    CoreError::Runtime("the connection pool lock was poisoned by a panicking caller".into())
}

#[derive(Debug)]
pub struct PooledConnection<'pool> {
    pool: &'pool Pool,
    conn: Option<Connection>,
    generation: u64,
}

impl std::ops::Deref for PooledConnection<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("pooled connection taken twice")
    }
}

impl std::ops::DerefMut for PooledConnection<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn.as_mut().expect("pooled connection taken twice")
    }
}

impl Drop for PooledConnection<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            if let Ok(mut inner) = self.pool.inner.lock() {
                let current = self.pool.generation.load(Ordering::Acquire);
                if self.generation == current {
                    inner.slots.push(Slot {
                        conn,
                        generation: self.generation,
                    });
                }
                inner.outstanding = inner.outstanding.saturating_sub(1);
            }
            self.pool.free.notify_one();
        }
    }
}

#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    readers: Arc<Pool>,
    writers: Pool,
    generation: Arc<AtomicU64>,
    maintenance: RwLock<()>,
    log_full: tokio::sync::Notify,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, CoreError> {
        Self::open_with_sizes(path, DEFAULT_READER_POOL, DEFAULT_WRITER_POOL)
    }

    pub fn open_with_sizes(path: &Path, readers: usize, writers: usize) -> Result<Self, CoreError> {
        require_sqlite_version(rusqlite::version_number())?;
        let generation = Arc::new(AtomicU64::new(0));
        let writers =
            Pool::open_with_generation(path, Access::Write, writers, Arc::clone(&generation))?;
        let readers = Arc::new(Pool::open_with_generation(
            path,
            Access::Read,
            readers,
            Arc::clone(&generation),
        )?);
        limit_process_heap(&*writers.checkout()?)?;
        Ok(Self {
            path: path.to_path_buf(),
            readers,
            writers,
            generation,
            maintenance: RwLock::new(()),
            log_full: tokio::sync::Notify::new(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn discard_idle_handles(&self) {
        self.readers.discard_idle();
        self.writers.discard_idle();
    }

    pub fn sqlite_cache_budget_bytes(&self) -> u64 {
        self.readers
            .cache_budget_bytes()
            .saturating_add(self.writers.cache_budget_bytes())
    }

    pub fn shrink_idle_memory(&self) -> usize {
        self.readers
            .shrink_idle_memory()
            .saturating_add(self.writers.shrink_idle_memory())
    }

    pub fn bump_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn with_maintenance<T>(&self, work: impl FnOnce() -> T) -> Result<T, CoreError> {
        let _guard = self.maintenance.write().map_err(|_| poisoned())?;
        self.discard_idle_handles();
        self.bump_generation();
        Ok(work())
    }

    pub fn readers(&self) -> &Pool {
        &self.readers
    }

    pub fn writers(&self) -> &Pool {
        &self.writers
    }

    pub fn with_read_conn<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        F: FnOnce(&Connection) -> Result<T, CoreError>,
    {
        let _guard = self.maintenance.read().map_err(|_| poisoned())?;
        let conn = self.readers.checkout()?;
        let _lending = spare::Lending::from(&self.readers);
        work(&conn)
    }

    pub fn with_write_conn<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, CoreError>,
    {
        let _guard = self.maintenance.read().map_err(|_| poisoned())?;
        let mut conn = self.writers.checkout()?;
        let value = work(&mut conn)?;
        self.watch_log_size();
        Ok(value)
    }

    pub fn with_write_txn<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, CoreError>,
    {
        let _guard = self.maintenance.read().map_err(|_| poisoned())?;
        let mut conn = self.writers.checkout()?;
        let txn = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = work(&txn)?;
        txn.commit()?;
        self.watch_log_size();
        Ok(value)
    }

    pub async fn read<T, F>(self: &Arc<Self>, work: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T, CoreError> + Send + 'static,
    {
        let store = Arc::clone(self);
        tokio::task::spawn_blocking(move || store.with_read_conn(work))
            .await
            .map_err(|err| CoreError::Runtime(format!("blocking read task failed: {err}")))?
    }

    pub async fn write<T, F>(self: &Arc<Self>, work: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T, CoreError> + Send + 'static,
    {
        let store = Arc::clone(self);
        tokio::task::spawn_blocking(move || store.with_write_txn(work))
            .await
            .map_err(|err| CoreError::Runtime(format!("blocking write task failed: {err}")))?
    }

    pub async fn write_conn<T, F>(self: &Arc<Self>, work: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, CoreError> + Send + 'static,
    {
        let store = Arc::clone(self);
        tokio::task::spawn_blocking(move || store.with_write_conn(work))
            .await
            .map_err(|err| CoreError::Runtime(format!("blocking write_conn task failed: {err}")))?
    }
}

pub fn restore_database(source: &Path, live: &Path) -> Result<(), CoreError> {
    sealed::replace_content(source, live, Duration::from_secs(5))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    data_dir: PathBuf,
    static_dir: Option<PathBuf>,
    worker_origin: Option<String>,
    reader_pool: usize,
    writer_pool: usize,
    archive_export_roots: Vec<PathBuf>,
}

impl RuntimeConfig {
    pub fn resolve(
        data_dir_env: Option<&str>,
        static_dir_env: Option<&str>,
        worker_origin_env: Option<&str>,
        home: Option<&Path>,
    ) -> Self {
        Self {
            data_dir: resolve_data_dir(data_dir_env, home),
            static_dir: static_dir_env.filter(|v| !v.is_empty()).map(PathBuf::from),
            worker_origin: worker_origin_env
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| v.trim_end_matches('/').to_string()),
            reader_pool: DEFAULT_READER_POOL,
            writer_pool: DEFAULT_WRITER_POOL,
            archive_export_roots: Vec::new(),
        }
    }

    pub fn from_env() -> Self {
        let data_dir = std::env::var(DATA_DIR_ENV).ok();
        let static_dir = std::env::var(STATIC_DIR_ENV).ok();
        let worker_origin = std::env::var(WORKER_ORIGIN_ENV).ok();
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty());
        Self::resolve(
            data_dir.as_deref(),
            static_dir.as_deref(),
            worker_origin.as_deref(),
            home.as_deref(),
        )
        .with_archive_export_roots(
            std::env::var_os("LATTICEAI_ARCHIVE_EXPORT_ROOTS")
                .map(|paths| std::env::split_paths(&paths).collect())
                .unwrap_or_default(),
        )
    }

    pub fn with_archive_export_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.archive_export_roots = roots;
        self
    }

    pub fn archive_export_roots(&self) -> &[PathBuf] {
        &self.archive_export_roots
    }

    pub fn with_pool_sizes(mut self, readers: usize, writers: usize) -> Self {
        self.reader_pool = readers;
        self.writer_pool = writers;
        self
    }

    pub fn with_worker_origin(mut self, origin: impl AsRef<str>) -> Self {
        let origin = origin.as_ref().trim().trim_end_matches('/');
        self.worker_origin = (!origin.is_empty()).then(|| origin.to_string());
        self
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn graph_db_path(&self) -> PathBuf {
        self.data_dir.join(DB_FILE_NAME)
    }

    pub fn state_file(&self, name: &str) -> PathBuf {
        self.data_dir.join(name)
    }

    pub fn static_dir(&self) -> Option<&Path> {
        self.static_dir.as_deref()
    }

    pub fn worker_origin(&self) -> Option<&str> {
        self.worker_origin.as_deref()
    }

    pub fn reader_pool(&self) -> usize {
        self.reader_pool
    }

    pub fn writer_pool(&self) -> usize {
        self.writer_pool
    }

    pub fn open_store(&self) -> Result<Store, CoreError> {
        Store::open_with_sizes(&self.graph_db_path(), self.reader_pool, self.writer_pool)
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self::from_env()
    }
}

pub mod erase;
pub mod local_state;
pub mod maintenance;
pub mod offline;
pub mod pages;
pub mod perception;
pub mod schema_v15;
pub mod sealed;
mod spare;
pub mod tables;
pub mod workspace;

#[cfg(test)]
mod tests;

pub fn backup_database(
    conn: &rusqlite::Connection,
    destination: &std::path::Path,
) -> Result<(), CoreError> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            CoreError::Io(format!(
                "cannot create the backup directory {}: {err}",
                parent.display()
            ))
        })?;
    }
    if destination.exists() {
        std::fs::remove_file(destination).map_err(|err| {
            CoreError::Io(format!(
                "cannot replace the backup target {}: {err}",
                destination.display()
            ))
        })?;
    }
    conn.execute_batch("PRAGMA wal_checkpoint(FULL)")?;
    conn.execute(
        "VACUUM INTO ?",
        rusqlite::params![destination.to_string_lossy()],
    )?;
    Ok(())
}
