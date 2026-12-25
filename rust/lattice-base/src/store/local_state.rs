use std::io;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};

use crate::store::tables::{state_files, Owner};

const DATABASE: &str = "local_state.sqlite";

fn open(path: &Path) -> io::Result<(Connection, &str)> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if state_files::owner_of(name) != Some(Owner::RustPlatform)
        || !name.ends_with(".json")
        || matches!(name, state_files::WORKSPACE_OS | state_files::AUDIT_LOG)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a local state store",
        ));
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let database = parent.canonicalize()?.join(DATABASE);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&database) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let conn = super::sealed::connect(
        &database,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(io::Error::other)?;
    conn.execute_batch(
        "PRAGMA secure_delete=ON;
        CREATE TABLE IF NOT EXISTS local_state(
            name TEXT PRIMARY KEY, payload TEXT NOT NULL CHECK(json_valid(payload)),
            revision INTEGER NOT NULL
        ) WITHOUT ROWID;",
    )
    .map_err(io::Error::other)?;
    Ok((conn, name))
}

fn lookup(conn: &Connection, key: &str) -> io::Result<Option<String>> {
    conn.query_row(
        "SELECT payload FROM local_state WHERE name=?1",
        [key],
        |row| row.get(0),
    )
    .optional()
    .map_err(io::Error::other)
}

pub fn read(path: &Path) -> io::Result<String> {
    if !path.with_file_name(DATABASE).try_exists()? && !path.try_exists()? {
        return Err(io::ErrorKind::NotFound.into());
    }
    let (mut conn, key) = open(path)?;
    if let Some(text) = lookup(&conn, key)? {
        return Ok(text);
    }
    if key == state_files::SESSIONS {
        return lattice_vault::files::read_to_string(path);
    }
    let txn = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(io::Error::other)?;
    if let Some(text) = lookup(&txn, key)? {
        return Ok(text);
    }
    let text = lattice_vault::files::read_to_string(path)?;
    txn.execute("INSERT INTO local_state VALUES(?1,?2,1)", (key, &text))
        .map_err(io::Error::other)?;
    txn.commit().map_err(io::Error::other)?;
    Ok(text)
}

pub fn write(
    path: &Path,
    text: &str,
    mirror: impl FnOnce(&Path, &str) -> io::Result<()>,
) -> io::Result<()> {
    let (mut conn, key) = open(path)?;
    let txn = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(io::Error::other)?;
    txn.execute(
        "INSERT INTO local_state VALUES(?1,?2,1)
        ON CONFLICT(name) DO UPDATE SET payload=excluded.payload,revision=revision+1",
        (key, text),
    )
    .map_err(io::Error::other)?;
    mirror(path, text)?;
    txn.commit().map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_once_and_rolls_back_if_the_mirror_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(state_files::INVITATIONS);
        std::fs::write(&path, "[]").unwrap();
        assert_eq!(read(&path).unwrap(), "[]");
        std::fs::write(&path, "[1]").unwrap();
        assert_eq!(read(&path).unwrap(), "[]");
        assert!(write(&path, "[2]", |_, _| Err(
            io::ErrorKind::PermissionDenied.into()
        ))
        .is_err());
        assert_eq!(read(&path).unwrap(), "[]");
        write(&path, "[3]", |p, s| std::fs::write(p, s)).unwrap();
        assert_eq!(read(&path).unwrap(), "[3]");
        assert_eq!(lattice_vault::files::read_to_string(path).unwrap(), "[3]");
        assert!(read(&dir.path().join(state_files::CHAT_HISTORY)).is_err());
    }
}
