//! Copies a store aside before this build raises it to a newer format.
//!
//! The copy is taken while the upgrade already holds the write lock, so nothing written by another
//! process can fall between the copy and the upgrade. Without a verified copy there is no upgrade.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lattice_base::store::{open_read_only, CoreError};
use rusqlite::backup::{Backup, StepResult};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::outbox::{read_lineage, regenerate_lineage};
use super::schema::KG_DB_FORMAT_VERSION;

const KEPT: usize = 3;
const COPY_PATIENCE: Duration = Duration::from_secs(5);

/// What a pre-upgrade copy holds and what became of the store it was taken from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpgradeBackup {
    pub file: String,
    pub from_format: i64,
    pub to_format: i64,
    pub lineage_before: Option<String>,
    pub lineage_after: Option<String>,
    pub bytes: u64,
    pub created_ms: u64,
}

/// What a restore put in place and where the replaced store went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoredUpgrade {
    pub restored: String,
    pub format: i64,
    pub replaced_store: Option<PathBuf>,
}

fn io(action: &str, path: &Path) -> impl FnOnce(std::io::Error) -> CoreError {
    let what = format!("{action} {}", path.display());
    move |err| CoreError::Io(format!("cannot {what}: {err}"))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn hex(bytes: [u8; 16]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

fn folder(db: &Path, kind: &str) -> PathBuf {
    db.with_file_name("backups").join(kind)
}

fn stem(db: &Path) -> String {
    db.file_stem().map_or_else(
        || "graph".into(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn private_folder(dir: &Path) -> Result<(), CoreError> {
    std::fs::create_dir_all(dir).map_err(io("create", dir))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(io("protect", dir))?;
    }
    Ok(())
}

fn format_of(conn: &Connection) -> Result<i64, CoreError> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

/// Copies `source` into a new file at `destination` and proves the copy readable.
fn copy_verified(source: &Path, destination: &Path) -> Result<(), CoreError> {
    copy(source, destination, true)
}

/// Copies the store at `db` as it is, damage included, before a repair changes it.
pub(crate) fn copy_for_repair(db: &Path) -> Result<PathBuf, CoreError> {
    let dir = folder(db, "pre-repair");
    let path = dir.join(format!("{}-{}.sqlite", stem(db), now_ms()));
    private_folder(&dir)?;
    copy(db, &path, false)?;
    Ok(path)
}

fn copy(source: &Path, destination: &Path, sound: bool) -> Result<(), CoreError> {
    let partial = destination.with_extension("partial");
    let copied = (|| {
        let _ = std::fs::remove_file(&partial);
        let from = open_read_only(source)?;
        let mut to = Connection::open(&partial)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))
                .map_err(io("protect", &partial))?;
        }
        let started = Instant::now();
        {
            let backup = Backup::new(&from, &mut to)?;
            loop {
                match backup.step(-1)? {
                    StepResult::Done => break,
                    _ if started.elapsed() >= COPY_PATIENCE => {
                        return Err(CoreError::Runtime("the store stayed busy".into()));
                    }
                    _ => std::thread::sleep(Duration::from_millis(25)),
                }
            }
        }
        if sound {
            let verdict: String = to.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
            if verdict != "ok" {
                return Err(CoreError::Runtime(format!(
                    "the copy is not sound: {verdict}"
                )));
            }
        }
        let _: String = to.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))?;
        drop(to);
        std::fs::File::open(&partial)
            .and_then(|file| file.sync_all())
            .map_err(io("flush", &partial))?;
        std::fs::rename(&partial, destination).map_err(io("keep", destination))
    })();
    if copied.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    copied
}

/// A copy whose upgrade has not been committed yet. Dropped, it takes the copy with it.
#[derive(Debug)]
pub(super) struct PendingBackup {
    path: PathBuf,
    record: UpgradeBackup,
    kept: bool,
}

impl PendingBackup {
    /// Records the finished upgrade next to the copy and lets the oldest copies go.
    ///
    /// The upgrade is committed by now, so a record that cannot be written is left out: a copy
    /// without one is described from its own contents.
    pub(super) fn keep(mut self, lineage_after: Option<[u8; 16]>) {
        self.kept = true;
        self.record.lineage_after = lineage_after.map(hex);
        let manifest = self.path.with_extension("json");
        if let Ok(body) = serde_json::to_vec_pretty(&self.record) {
            let _ = std::fs::write(&manifest, body);
        }
        let Some(dir) = self.path.parent() else {
            return;
        };
        for old in list(dir).unwrap_or_default().into_iter().skip(KEPT) {
            let file = dir.join(&old.file);
            let _ = std::fs::remove_file(&file);
            let _ = std::fs::remove_file(file.with_extension("json"));
        }
    }
}

impl Drop for PendingBackup {
    fn drop(&mut self) {
        if !self.kept {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Whether any table holds a row. A new store, whose tables were just created, has nothing to lose.
fn holds_rows(conn: &Connection) -> Result<bool, CoreError> {
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for table in tables {
        let quoted = table.replace('"', "\"\"");
        let filled: bool = conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM \"{quoted}\")"),
            [],
            |row| row.get(0),
        )?;
        if filled {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Copies the store behind `txn` aside when this build is about to raise its format.
///
/// `txn` must hold the write lock and must not have written yet.
pub(super) fn set_aside(txn: &Connection) -> Result<Option<PendingBackup>, CoreError> {
    let from = format_of(txn)?;
    if from >= KG_DB_FORMAT_VERSION {
        return Ok(None);
    }
    let Some(db) = txn
        .path()
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
    else {
        return Ok(None);
    };
    if !holds_rows(txn)? {
        return Ok(None);
    }
    let lineage = read_lineage(txn)?.map(hex);
    let created_ms = now_ms();
    let dir = folder(&db, "pre-upgrade");
    let mark = lineage.as_deref().map_or("none", |known| &known[..8]);
    let file = format!(
        "{}-v{from}-to-v{KG_DB_FORMAT_VERSION}-{mark}-{created_ms}.sqlite",
        stem(&db)
    );
    let path = dir.join(&file);
    private_folder(&dir)
        .and_then(|()| copy_verified(&db, &path))
        .map_err(|err| {
            CoreError::Io(format!(
                "the knowledge graph was not upgraded because it could not be backed up first: \
                 {err}. Free some disk space or make {} writable, then start again.",
                dir.display()
            ))
        })?;
    let bytes = std::fs::metadata(&path).map_or(0, |meta| meta.len());
    Ok(Some(PendingBackup {
        path,
        record: UpgradeBackup {
            file,
            from_format: from,
            to_format: KG_DB_FORMAT_VERSION,
            lineage_before: lineage,
            lineage_after: None,
            bytes,
            created_ms,
        },
        kept: false,
    }))
}

fn describe(path: &Path) -> Option<UpgradeBackup> {
    let meta = std::fs::metadata(path).ok()?;
    let conn = open_read_only(path).ok()?;
    let created_ms = meta
        .modified()
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .and_then(|since| u64::try_from(since.as_millis()).ok())
        .unwrap_or(0);
    Some(UpgradeBackup {
        file: path.file_name()?.to_string_lossy().into_owned(),
        from_format: format_of(&conn).ok()?,
        to_format: KG_DB_FORMAT_VERSION,
        lineage_before: read_lineage(&conn).ok().flatten().map(hex),
        lineage_after: None,
        bytes: meta.len(),
        created_ms,
    })
}

fn list(dir: &Path) -> Result<Vec<UpgradeBackup>, CoreError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(io("read", dir)(err)),
    };
    let mut found: Vec<UpgradeBackup> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "sqlite"))
        .filter_map(|path| {
            std::fs::read(path.with_extension("json"))
                .ok()
                .and_then(|raw| serde_json::from_slice::<UpgradeBackup>(&raw).ok())
                .filter(|record| {
                    path.file_name()
                        .is_some_and(|name| name == record.file.as_str())
                })
                .or_else(|| describe(&path))
        })
        .collect();
    found.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(b.file.cmp(&a.file)));
    Ok(found)
}

/// The copies taken before upgrades of the store at `db`, newest first.
pub fn upgrade_backups(db: &Path) -> Result<Vec<UpgradeBackup>, CoreError> {
    list(&folder(db, "pre-upgrade"))
}

/// Fails unless no other connection to the store is open anywhere.
pub(crate) fn hold_alone(db: &Path) -> Result<(), CoreError> {
    let conn = Connection::open(db)?;
    conn.busy_timeout(Duration::from_millis(500))?;
    let alone = conn
        .query_row("PRAGMA locking_mode=EXCLUSIVE", [], |_| Ok(()))
        .and_then(|()| conn.execute_batch("BEGIN EXCLUSIVE; COMMIT;"));
    match alone {
        Err(rusqlite::Error::SqliteFailure(err, _))
            if matches!(
                err.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            Err(CoreError::InvalidRequest(
                "the knowledge graph is in use; stop Lattice AI first".into(),
            ))
        }
        _ => Ok(()),
    }
}

fn beside(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Puts a pre-upgrade copy back in place of the store at `db`.
///
/// `name` picks a copy from [`upgrade_backups`]; without it the newest is used. The store that is
/// replaced is kept under `backups/pre-restore`, whatever state it is in. The restored store keeps
/// its old format, so the build that wrote it can open it again.
pub fn restore_upgrade_backup(db: &Path, name: Option<&str>) -> Result<RestoredUpgrade, CoreError> {
    let known = upgrade_backups(db)?;
    let chosen = match name {
        Some(name) => known.into_iter().find(|backup| backup.file == name),
        None => known.into_iter().next(),
    }
    .ok_or_else(|| {
        CoreError::InvalidRequest(match name {
            Some(name) => format!("there is no pre-upgrade backup named {name}"),
            None => "there is no pre-upgrade backup to restore".into(),
        })
    })?;
    let source = folder(db, "pre-upgrade").join(&chosen.file);
    let incoming = beside(db, ".restoring");
    copy_verified(&source, &incoming)?;
    let placed = place(db, &incoming, &chosen);
    if placed.is_err() {
        let _ = std::fs::remove_file(&incoming);
    }
    placed
}

fn place(db: &Path, incoming: &Path, chosen: &UpgradeBackup) -> Result<RestoredUpgrade, CoreError> {
    let format = {
        let conn = Connection::open(incoming)?;
        let format = format_of(&conn)?;
        if format != chosen.from_format {
            return Err(CoreError::InvalidRequest(format!(
                "the backup {} holds format {format}, not {}",
                chosen.file, chosen.from_format
            )));
        }
        if read_lineage(&conn)?.is_some() {
            regenerate_lineage(&conn)?;
        }
        format
    };
    let mut replaced_store = None;
    if db.exists() {
        hold_alone(db)?;
        let dir = folder(db, "pre-restore").join(now_ms().to_string());
        private_folder(&dir)?;
        let kept = dir.join(db.file_name().unwrap_or_default());
        for suffix in ["", "-wal"] {
            let from = beside(db, suffix);
            if from.exists() {
                let to = beside(&kept, suffix);
                std::fs::rename(&from, &to).map_err(io("set aside", &from))?;
            }
        }
        replaced_store = Some(kept);
    }
    let _ = std::fs::remove_file(beside(db, "-shm"));
    std::fs::rename(incoming, db).map_err(io("put in place", db))?;
    Ok(RestoredUpgrade {
        restored: chosen.file.clone(),
        format,
        replaced_store,
    })
}
