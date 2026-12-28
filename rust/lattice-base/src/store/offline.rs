//! Coordinates offline graph maintenance and recovery before SQLite can create a missing graph.
use super::CoreError;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

fn beside(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn io(err: &std::io::Error) -> CoreError {
    CoreError::Io(err.to_string())
}

fn busy(err: &std::fs::TryLockError) -> CoreError {
    CoreError::InvalidRequest(format!("the knowledge graph is in use: {err}"))
}

fn lock(db: &Path) -> Result<File, CoreError> {
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(beside(db, ".maintenance.lock"))
        .map_err(|e| io(&e))
}

fn marker(db: &Path) -> PathBuf {
    beside(db, ".upgrade-pending")
}

pub(super) fn on_open(db: &Path) -> Result<Option<File>, CoreError> {
    if db
        .file_name()
        .is_none_or(|name| name != crate::paths::DB_FILE_NAME)
        && !beside(db, ".maintenance.lock")
            .try_exists()
            .map_err(|e| io(&e))?
        && !marker(db).try_exists().map_err(|e| io(&e))?
    {
        return Ok(None);
    }
    shared(db).map(Some)
}

pub(super) fn shared(db: &Path) -> Result<File, CoreError> {
    let file = lock(db)?;
    file.try_lock_shared().map_err(|e| busy(&e))?;
    if marker(db).try_exists().map_err(|e| io(&e))? {
        file.unlock().map_err(|e| io(&e))?;
        file.try_lock().map_err(|e| busy(&e))?;
        recover(db)?;
        file.unlock().map_err(|e| io(&e))?;
        file.try_lock_shared().map_err(|e| busy(&e))?;
        if marker(db).try_exists().map_err(|e| io(&e))? {
            return Err(CoreError::Runtime("Restore interrupted again".into()));
        }
    }
    Ok(file)
}

pub struct Maintenance {
    db: PathBuf,
    _guard: File,
}

impl Maintenance {
    pub fn acquire(db: &Path) -> Result<Self, CoreError> {
        let file = lock(db)?;
        file.try_lock().map_err(|e| busy(&e))?;
        recover(db)?;
        Ok(Self {
            db: db.to_owned(),
            _guard: file,
        })
    }

    pub fn connection(&self) -> Result<rusqlite::Connection, CoreError> {
        use rusqlite::OpenFlags;
        super::sealed::connect_locked(
            &self.db,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    }

    pub fn replace(&self, incoming: &Path, stamp: u64) -> Result<PathBuf, CoreError> {
        let db = &self.db;
        let kept = backup(db, stamp);
        if kept.try_exists().map_err(|e| io(&e))? {
            return Err(CoreError::Io("Backup exists".into()));
        }
        let journal = marker(db);
        let mut file = File::options()
            .create_new(true)
            .write(true)
            .open(&journal)
            .map_err(|e| io(&e))?;
        file.write_all(&stamp.to_le_bytes()).map_err(|e| io(&e))?;
        file.sync_all().map_err(|e| io(&e))?;
        drop(file);
        sync_parent(db)?;
        let install = || -> Result<(), CoreError> {
            fs::rename(db, &kept).map_err(|e| io(&e))?;
            for suffix in ["-wal", "-shm", "-journal"] {
                let part = beside(db, suffix);
                if part.try_exists().map_err(|e| io(&e))? {
                    fs::rename(part, beside(&kept, suffix)).map_err(|e| io(&e))?;
                }
            }
            sync_parent(&kept)?;
            sync_parent(db)?;
            fs::rename(incoming, db).map_err(|e| io(&e))?;
            sync_parent(db)
        };
        let result = install();
        recover(db)?;
        result.map(|()| kept)
    }
}

fn backup(db: &Path, stamp: u64) -> PathBuf {
    db.with_file_name("backups")
        .join("pre-restore")
        .join(stamp.to_string())
        .join(db.file_name().unwrap_or_default())
}

fn sync_parent(path: &Path) -> Result<(), CoreError> {
    #[cfg(unix)]
    File::open(
        path.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )
    .and_then(|file| file.sync_all())
    .map_err(|e| io(&e))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn recover(db: &Path) -> Result<(), CoreError> {
    let journal = marker(db);
    if !journal.try_exists().map_err(|e| io(&e))? {
        return Ok(());
    }
    if !db.try_exists().map_err(|e| io(&e))? {
        use std::io::Read;
        let mut bytes = [0; 8];
        let mut file = File::open(&journal).map_err(|e| io(&e))?;
        if file.metadata().map_err(|e| io(&e))?.len() != 8 {
            return Err(CoreError::Io("Invalid restore journal".into()));
        }
        file.read_exact(&mut bytes).map_err(|e| io(&e))?;
        let stamp = u64::from_le_bytes(bytes);
        let kept = backup(db, stamp);
        for suffix in ["-wal", "-shm", "-journal", ""] {
            let old = beside(&kept, suffix);
            if old.try_exists().map_err(|e| io(&e))? {
                let live = beside(db, suffix);
                if live.try_exists().map_err(|e| io(&e))? {
                    return Err(CoreError::Io("Conflicting restore files".into()));
                }
                fs::rename(old, live).map_err(|e| io(&e))?;
            }
        }
        if !db.try_exists().map_err(|e| io(&e))? {
            return Err(CoreError::Io("Missing original graph".into()));
        }
        sync_parent(db)?;
    }
    fs::remove_file(journal).map_err(|e| io(&e))?;
    sync_parent(db)
}

#[test]
fn interrupted_moves_recover_before_any_open() {
    for moved in 0..=2 {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("graph");
        let kept = backup(&db, 42);
        fs::create_dir_all(kept.parent().unwrap()).unwrap();
        let turn = Maintenance::acquire(&db).unwrap();
        assert!(shared(&db).is_err());
        fs::write(marker(&db), 42u64.to_le_bytes()).unwrap();
        for (i, suffix) in ["", "-wal"].iter().enumerate() {
            fs::write(beside(if i < moved { &kept } else { &db }, suffix), suffix).unwrap();
        }
        drop(turn);
        let _open = shared(&db).unwrap();
        assert!(Maintenance::acquire(&db).is_err());
        assert!(db.exists() && !marker(&db).exists());
        assert_eq!(fs::read(beside(&db, "-wal")).unwrap(), b"-wal");
    }
}

#[test]
fn individual_graph_connections_hold_their_turn_until_close() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(crate::paths::DB_FILE_NAME);
    let connection = super::open_read_write(&db).unwrap();
    assert!(Maintenance::acquire(&db).is_err());
    drop(connection);
    let turn = Maintenance::acquire(&db).unwrap();
    assert!(super::open_read_only(&db).is_err());
    drop(turn);
    let reader = super::open_read_only(&db).unwrap();
    assert!(Maintenance::acquire(&db).is_err());
    drop(reader);
    assert!(Maintenance::acquire(&db).is_ok());
}
