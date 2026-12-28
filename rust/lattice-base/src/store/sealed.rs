//! Encrypted database files: opening them, and moving a database between forms.
//!
//! A protected data folder keeps its databases in SQLCipher files. The first sixteen bytes of such
//! a file are its salt, and the first four of those name the key, so a file needs nothing beside it
//! to be opened. A plain file starts with SQLite's own magic and is opened without a key.

use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use lattice_vault::registry::{self, Protection};
use lattice_vault::{Intent, Key, Vault};
use rusqlite::{ffi, params, Connection, OpenFlags};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{CoreError, WRITE_BUSY_TIMEOUT_MS};

const MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// Ends the name of a copy that is not in use yet.
pub const UNFINISHED: &str = ".sealing";

/// Folders below the data folder that hold databases besides the folder itself.
const FOLDERS: &[&str] = &["backups", "sidecar_backups", "packs"];

type Salt = [u8; 16];

/// What the first bytes of a database file say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Header {
    Empty,
    Plain,
    Other([u8; 16]),
}

fn classify(bytes: Option<Salt>) -> Header {
    match bytes {
        None => Header::Empty,
        Some(bytes) if bytes == *MAGIC => Header::Plain,
        Some(bytes) => Header::Other(bytes),
    }
}

fn io_error(what: &str, path: &Path, error: &std::io::Error) -> CoreError {
    CoreError::Io(format!("cannot {what} {}: {error}", path.display()))
}

/// Reads the start of a database that no connection of this process has open.
///
/// On Unix, closing any handle to a file drops every lock this process holds on it, so this must
/// not be used on a database in use. [`connect`] asks SQLite's own handle instead.
pub fn header_of_file(path: &Path) -> Result<Header, CoreError> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|error| io_error("open", path, &error))?;
    let mut bytes = [0; 16];
    match file.read_exact(&mut bytes) {
        Ok(()) => Ok(classify(Some(bytes))),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(Header::Empty),
        Err(error) => Err(io_error("read", path, &error)),
    }
}

fn header_of(conn: &Connection) -> Result<Header, CoreError> {
    let mut file: *mut ffi::sqlite3_file = std::ptr::null_mut();
    let mut bytes = [0u8; 16];
    // SAFETY: the connection outlives the block, and the file object SQLite gives is used only here.
    let code = unsafe {
        let code = ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            ffi::SQLITE_FCNTL_FILE_POINTER,
            std::ptr::from_mut(&mut file).cast(),
        );
        let methods = if code == ffi::SQLITE_OK && !file.is_null() {
            (*file).pMethods.as_ref()
        } else {
            None
        };
        match methods.and_then(|methods| methods.xRead) {
            Some(read) => read(file, bytes.as_mut_ptr().cast(), 16, 0),
            None => return Ok(Header::Empty),
        }
    };
    match code {
        ffi::SQLITE_OK => Ok(classify(Some(bytes))),
        ffi::SQLITE_IOERR_SHORT_READ => Ok(Header::Empty),
        code => Err(CoreError::Sqlite(rusqlite::Error::SqliteFailure(
            ffi::Error::new(code),
            None,
        ))),
    }
}

/// The key as SQLCipher takes it: the raw key and the salt, so nothing is derived again.
fn key_text(key: &Key, salt: &Salt) -> Zeroizing<String> {
    use std::fmt::Write as _;
    let mut text = Zeroizing::new(String::with_capacity(99));
    text.push_str("x'");
    for byte in key.bytes().iter().chain(salt) {
        let _ = write!(text, "{byte:02x}");
    }
    text.push('\'');
    text
}

/// Makes this process check pages with HMAC-SHA256, which costs less per page than the
/// usual HMAC-SHA512. SQLCipher keeps the choice for the process, so it is made before the first key.
fn choose_page_check(conn: &Connection) -> Result<(), CoreError> {
    static CHOSEN: Mutex<bool> = Mutex::new(false);
    let mut chosen = CHOSEN.lock().unwrap_or_else(PoisonError::into_inner);
    if !*chosen {
        conn.execute_batch("PRAGMA cipher_default_hmac_algorithm=HMAC_SHA256;")?;
        *chosen = true;
    }
    Ok(())
}

fn set_key(conn: &Connection, key: &Key, salt: &Salt) -> Result<(), CoreError> {
    choose_page_check(conn)?;
    let text = key_text(key, salt);
    let length = i32::try_from(text.len())
        .map_err(|_| CoreError::Runtime("the database key is too long".into()))?;
    // SAFETY: the connection is open and the text outlives the call, which copies it.
    let code = unsafe {
        ffi::sqlite3_key_v2(
            conn.handle(),
            c"main".as_ptr(),
            text.as_ptr().cast(),
            length,
        )
    };
    if code == ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(CoreError::Sqlite(rusqlite::Error::SqliteFailure(
            ffi::Error::new(code),
            None,
        )))
    }
}

/// Whether this connection reads an encrypted file.
pub fn is_sealed(conn: &Connection) -> bool {
    conn.query_row("PRAGMA cipher_status", [], |row| row.get::<_, String>(0))
        .is_ok_and(|status| status == "1")
}

fn vault_error(error: lattice_vault::VaultError) -> CoreError {
    match error {
        lattice_vault::VaultError::Locked(_) => CoreError::Locked(error.to_string()),
        other => CoreError::Runtime(other.to_string()),
    }
}

fn locked(root: &Path) -> CoreError {
    vault_error(lattice_vault::VaultError::Locked(
        root.display().to_string(),
    ))
}

fn unknown_key(path: &Path) -> CoreError {
    CoreError::Sqlite(rusqlite::Error::SqliteFailure(
        ffi::Error::new(ffi::SQLITE_NOTADB),
        Some(format!(
            "{} is damaged, or it is encrypted with a key that is not here",
            path.display()
        )),
    ))
}

fn is_not_a_database(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase)
}

/// Writes the first page at once, so that two connections cannot pick two salts for one file.
fn begin_file(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(Duration::from_millis(u64::from(WRITE_BUSY_TIMEOUT_MS)))?;
    conn.execute_batch(
        "PRAGMA temp_store=MEMORY; PRAGMA auto_vacuum=INCREMENTAL; BEGIN IMMEDIATE; COMMIT;",
    )
}

/// Opens the database at `path` in whichever form it has.
///
/// A new file in a protected folder starts encrypted. A folder that is protected but was not opened
/// in this process gives [`CoreError::Locked`], also for a new file, because an empty plain database
/// must never take the place of an encrypted one.
pub fn connect(path: &Path, flags: OpenFlags) -> Result<Connection, CoreError> {
    let guard = super::offline::on_open(path)?;
    let conn = connect_locked(path, flags)?;
    if let Some(file) = guard {
        // SAFETY: SQLite owns this File under a private name until close. The returned pointer is never used and no rusqlite callback is replaced.
        unsafe {
            conn.set_clientdata(c"lattice.graph.maintenance", Some(file))?;
        }
    }
    Ok(conn)
}

pub(super) fn connect_locked(path: &Path, flags: OpenFlags) -> Result<Connection, CoreError> {
    let writes = flags.contains(OpenFlags::SQLITE_OPEN_READ_WRITE);
    for _ in 0..3 {
        let protection = registry::protection_of(path);
        let existed = path.exists();
        if let (Protection::Locked(root), false) = (&protection, existed) {
            return Err(locked(root));
        }
        let conn = Connection::open_with_flags(path, flags)?;
        match header_of(&conn)? {
            Header::Plain => return Ok(conn),
            Header::Empty => match protection {
                Protection::Open(vault) if writes && vault.intent() != Intent::Remove => {
                    let salt = vault.new_database_salt().map_err(vault_error)?;
                    let key = vault.database_key(&salt).map_err(vault_error)?;
                    set_key(&conn, &key, &salt)?;
                    match begin_file(&conn) {
                        Ok(()) if header_of(&conn)? == Header::Other(salt) => return Ok(conn),
                        Ok(()) => {}
                        Err(error) if is_not_a_database(&error) => {}
                        Err(error) => return Err(error.into()),
                    }
                }
                Protection::Locked(root) if writes => return Err(locked(&root)),
                _ => return Ok(conn),
            },
            Header::Other(salt) => {
                if let Some(key) = registry::database_key(path, &salt) {
                    set_key(&conn, &key, &salt)?;
                    conn.execute_batch("PRAGMA temp_store=MEMORY;")?;
                    return Ok(conn);
                }
                return match protection {
                    Protection::Locked(root) => Err(locked(&root)),
                    Protection::Open(_) => Err(unknown_key(path)),
                    Protection::None => Ok(conn),
                };
            }
        }
    }
    Err(CoreError::Runtime(format!(
        "another program keeps creating {}",
        path.display()
    )))
}

/// Opens a database for reading and writing, and creates it when it is missing.
pub fn connect_to_write(path: &Path) -> Result<Connection, CoreError> {
    connect(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

/// How a copy is to be written.
pub enum Form<'a> {
    Plain,
    Sealed(&'a Vault),
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Every table whose rows are stored in the file, with its columns.
fn tables(conn: &Connection) -> Result<Vec<(String, bool, Vec<String>)>, CoreError> {
    let mut listed = conn.prepare(
        "SELECT name, wr FROM pragma_table_list
         WHERE schema='main' AND type IN ('table','shadow') AND name<>'sqlite_schema'
         ORDER BY name",
    )?;
    let names = listed
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut columns = conn.prepare("SELECT name FROM pragma_table_xinfo(?1) WHERE hidden=0")?;
    names
        .into_iter()
        .map(|(name, without_rowid)| {
            let columns = columns
                .query_map([&name], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok((name, without_rowid, columns))
        })
        .collect()
}

/// The name that reaches the rowid, unless the table has columns with all of its names.
fn rowid_name(columns: &[String]) -> Option<&'static str> {
    ["rowid", "_rowid_", "oid"].into_iter().find(|name| {
        !columns
            .iter()
            .any(|column| column.eq_ignore_ascii_case(name))
    })
}

/// A digest of every row of one table, rowids included.
fn digest(
    conn: &Connection,
    schema: &str,
    table: &str,
    rowid: Option<&str>,
    columns: &[String],
) -> Result<(u64, [u8; 32]), CoreError> {
    use rusqlite::types::ValueRef;
    let list = columns
        .iter()
        .map(|column| quoted(column))
        .collect::<Vec<_>>()
        .join(",");
    let (first, order) = match rowid {
        Some(rowid) => (format!("{rowid},"), format!(" ORDER BY {rowid}")),
        None => (String::new(), String::new()),
    };
    let mut statement = conn.prepare(&format!(
        "SELECT {first}{list} FROM {schema}.{}{order}",
        quoted(table)
    ))?;
    let width = statement.column_count();
    let mut rows = statement.query([])?;
    let mut hash = Sha256::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        for column in 0..width {
            let (kind, bytes): (u8, &[u8]) = match row.get_ref(column)? {
                ValueRef::Null => (0, &[]),
                ValueRef::Integer(number) => {
                    hash.update([1]);
                    hash.update(number.to_le_bytes());
                    continue;
                }
                ValueRef::Real(number) => {
                    hash.update([2]);
                    hash.update(number.to_bits().to_le_bytes());
                    continue;
                }
                ValueRef::Text(text) => (3, text),
                ValueRef::Blob(blob) => (4, blob),
            };
            hash.update([kind]);
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
    }
    Ok((count, hash.finalize().into()))
}

pub(super) fn differs(what: &str) -> CoreError {
    CoreError::Runtime(format!("the copy of the database differs: {what}"))
}

/// Compares every object and every row of `main` with the attached copy.
fn verify_copy(conn: &Connection) -> Result<(), CoreError> {
    for (one, other) in [("main", "copy"), ("copy", "main")] {
        let odd: Option<String> = conn.query_row(
            &format!(
                "SELECT group_concat(name) FROM (
                   SELECT type,name,tbl_name,sql FROM {one}.sqlite_schema
                   EXCEPT SELECT type,name,tbl_name,sql FROM {other}.sqlite_schema)"
            ),
            [],
            |row| row.get(0),
        )?;
        if let Some(odd) = odd {
            return Err(differs(&odd));
        }
    }
    for (table, without_rowid, columns) in tables(conn)? {
        let rowid = if without_rowid {
            None
        } else {
            rowid_name(&columns)
        };
        let source = digest(conn, "main", &table, rowid, &columns)?;
        if digest(conn, "copy", &table, rowid, &columns)? == source {
            continue;
        }
        let Some(rowid) = rowid else {
            return Err(differs(&table));
        };
        let list = columns
            .iter()
            .map(|column| quoted(column))
            .collect::<Vec<_>>()
            .join(",");
        let name = quoted(&table);
        conn.execute_batch(&format!(
            "DELETE FROM copy.{name};
             INSERT INTO copy.{name}({rowid},{list}) SELECT {rowid},{list} FROM main.{name};"
        ))?;
        if digest(conn, "copy", &table, Some(rowid), &columns)? != source {
            return Err(differs(&table));
        }
    }
    let verdict: String = conn.query_row("PRAGMA copy.integrity_check(1)", [], |row| row.get(0))?;
    if verdict != "ok" {
        return Err(differs(&verdict));
    }
    Ok(())
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn remove_if_there(path: &Path) -> Result<(), CoreError> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            Err(io_error("remove", path, &error))
        }
        _ => Ok(()),
    }
}

pub(super) fn remove_database(path: &Path) -> Result<(), CoreError> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        remove_if_there(&beside(path, suffix))?;
    }
    Ok(())
}

/// Writes everything in the open database to a new file and compares the two.
fn export(conn: &Connection, destination: &Path, form: &Form<'_>) -> Result<(), CoreError> {
    remove_database(destination)?;
    private_file(destination)?;
    choose_page_check(conn)?;
    let key = match form {
        Form::Plain => Zeroizing::new(String::new()),
        Form::Sealed(vault) => {
            let salt = vault.new_database_salt().map_err(vault_error)?;
            key_text(&vault.database_key(&salt).map_err(vault_error)?, &salt)
        }
    };
    conn.execute(
        "ATTACH DATABASE ?1 AS copy KEY ?2",
        params![destination.to_string_lossy(), key.as_str()],
    )?;
    let copied = (|| {
        let pragma = |name: &str| -> rusqlite::Result<i64> {
            conn.query_row(&format!("PRAGMA main.{name}"), [], |row| row.get(0))
        };
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys=OFF; PRAGMA temp_store=MEMORY; PRAGMA copy.auto_vacuum={};",
            pragma("auto_vacuum")?
        ))?;
        // WHY: every table and index is a transaction of its own, and the finished file is stored on disk once below.
        conn.execute_batch("PRAGMA copy.synchronous=OFF;")?;
        conn.query_row("PRAGMA copy.journal_mode=MEMORY", [], |_| Ok(()))?;
        conn.query_row("SELECT sqlcipher_export('copy')", [], |_| Ok(()))?;
        conn.execute_batch(&format!(
            "PRAGMA copy.user_version={}; PRAGMA copy.application_id={};",
            pragma("user_version")?,
            pragma("application_id")?
        ))?;
        verify_copy(conn)
    })();
    let detached = conn.execute_batch("DETACH DATABASE copy;");
    copied?;
    detached?;
    sync_file(destination)
}

#[cfg(unix)]
pub(super) fn private_file(path: &Path) -> Result<(), CoreError> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map(drop)
        .map_err(|error| io_error("create", path, &error))
}

#[cfg(not(unix))]
pub(super) fn private_file(path: &Path) -> Result<(), CoreError> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(drop)
        .map_err(|error| io_error("create", path, &error))
}

pub(super) fn sync_file(path: &Path) -> Result<(), CoreError> {
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| io_error("store", path, &error))
}

fn sync_folder_of(path: &Path) {
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        if let Ok(folder) = std::fs::File::open(folder) {
            let _ = folder.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Copies the database at `source` into a new file of the given form and compares every row.
pub fn copy_database(source: &Path, destination: &Path, form: &Form<'_>) -> Result<(), CoreError> {
    let conn = connect(
        source,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_millis(u64::from(WRITE_BUSY_TIMEOUT_MS)))?;
    let copied = export(&conn, destination, form);
    if copied.is_err() {
        let _ = remove_database(destination);
    }
    copied
}

/// The content of a database that nobody has open, as a plain database image in memory.
///
/// Archives carry this form, because a file that only this device can open could not be restored
/// anywhere else.
pub fn image(path: &Path) -> Result<Zeroizing<Vec<u8>>, CoreError> {
    if header_of_file(path)? == Header::Plain {
        return std::fs::read(path)
            .map(Zeroizing::new)
            .map_err(|error| io_error("read", path, &error));
    }
    let mut conn = super::open_read_only(path)?;
    let image = conn.serialize("main")?;
    Ok(Zeroizing::new(image.to_vec()))
}

/// Writes a plain database image to a new file, encrypted where the folder is protected.
pub fn place_image(image: &[u8], destination: &Path) -> Result<(), CoreError> {
    let vault = match registry::protection_of(destination) {
        Protection::Open(vault) if vault.intent() != Intent::Remove => vault,
        Protection::Locked(root) => return Err(locked(&root)),
        _ => {
            return std::fs::write(destination, image)
                .map_err(|error| io_error("write", destination, &error))
        }
    };
    if !image.starts_with(MAGIC) {
        return Err(CoreError::Runtime("this is not a database".into()));
    }
    let mut image = Zeroizing::new(image.to_vec());
    // WHY: an image in memory has no log beside it, and SQLite refuses one that names a log.
    if let Some(versions) = image.get_mut(18..20) {
        versions.fill(1);
    }
    let mut conn = Connection::open_in_memory()?;
    conn.execute_batch("PRAGMA trusted_schema=OFF")?;
    let size = image.len();
    conn.deserialize_read_exact("main", image.as_slice(), size, false)?;
    let placed = export(&conn, destination, &Form::Sealed(&vault));
    if placed.is_err() {
        let _ = remove_database(destination);
    }
    placed
}

/// Overwrites and removes a file that had readable content.
///
/// Solid-state drives and copy-on-write file systems may keep the old blocks for a while, which no
/// program can prevent. Full-disk encryption covers those.
fn wipe(mut file: std::fs::File) -> std::io::Result<()> {
    let length = file.metadata()?.len();
    file.rewind()?;
    let zeros = vec![0u8; 1024 * 1024];
    let mut left = length;
    while left > 0 {
        let step = left.min(zeros.len() as u64);
        file.write_all(&zeros[..usize::try_from(step).unwrap_or(zeros.len())])?;
        left -= step;
    }
    file.sync_all()
}

/// Whether a log beside a database still holds something that the database lacks.
///
/// A program that is cut off can leave a finished rollback journal, whose start SQLite has
/// overwritten with zeros. Everything in it is in the database already.
fn is_needed(log: &Path) -> Result<bool, CoreError> {
    match header_of_file(log) {
        Ok(Header::Empty) => Ok(false),
        Ok(Header::Other(start)) => Ok(start[..8] != [0; 8]),
        Ok(Header::Plain) => Ok(true),
        Err(_) if !log.exists() => Ok(false),
        Err(error) => Err(error),
    }
}

/// Wipes and removes a log that is no longer needed, because it holds pages of the database.
fn clear(log: &Path) -> Result<(), CoreError> {
    match std::fs::OpenOptions::new().read(true).write(true).open(log) {
        Ok(file) => wipe(file).map_err(|error| io_error("clear", log, &error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(io_error("open", log, &error)),
    }
    remove_if_there(log)
}

/// Whether the file already has the form that the data folder asks for.
fn has_form(header: Header, vault: &Vault) -> bool {
    match (header, vault.intent()) {
        (Header::Empty, _) | (Header::Plain, Intent::Remove) => true,
        (Header::Plain, _) => false,
        (Header::Other(salt), Intent::Remove) => vault.database_key(&salt).is_err(),
        (Header::Other(salt), _) => vault.is_current(&salt) || vault.database_key(&salt).is_err(),
    }
}

/// Moves one database file to the form that its data folder asks for.
///
/// The new file is complete, compared and stored on disk before it takes the old one's name, so a
/// stop at any moment leaves one whole database under that name. Returns whether it changed.
fn convert(path: &Path, vault: &Vault) -> Result<bool, CoreError> {
    let staged = beside(path, UNFINISHED);
    remove_database(&staged)?;
    if has_form(header_of_file(path)?, vault) {
        return Ok(false);
    }
    let form = if vault.intent() == Intent::Remove {
        Form::Plain
    } else {
        Form::Sealed(vault)
    };
    let journal_mode = {
        let conn = connect(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(500))?;
        let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        let now: String = conn
            .query_row("PRAGMA locking_mode=EXCLUSIVE", [], |_| Ok(()))
            .and_then(|()| conn.query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0)))
            .map_err(|error| in_use(path, error))?;
        if now != "delete" {
            return Err(CoreError::Runtime(format!(
                "{} is in use by another program",
                path.display()
            )));
        }
        conn.execute_batch("BEGIN EXCLUSIVE; COMMIT;")
            .map_err(|error| in_use(path, error))?;
        if let Err(error) = export(&conn, &staged, &form) {
            let _ = remove_database(&staged);
            return Err(error);
        }
        mode
    };
    for suffix in ["-journal", "-wal"] {
        let log = beside(path, suffix);
        if is_needed(&log)? {
            remove_database(&staged)?;
            return Err(CoreError::Runtime(format!(
                "{} was not closed",
                log.display()
            )));
        }
        clear(&log)?;
    }
    remove_if_there(&beside(path, "-shm"))?;
    let old = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|error| io_error("open", path, &error))?;
    std::fs::rename(&staged, path).map_err(|error| io_error("replace", path, &error))?;
    sync_folder_of(path);
    if vault.intent() != Intent::Remove {
        wipe(old).map_err(|error| io_error("clear the old copy of", path, &error))?;
    }
    if journal_mode.eq_ignore_ascii_case("wal") {
        let conn = connect_to_write(path)?;
        conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    }
    Ok(true)
}

fn in_use(path: &Path, error: rusqlite::Error) -> CoreError {
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
            CoreError::Runtime(format!("{} is in use by another program", path.display()))
        }
        _ => error.into(),
    }
}

/// The database files of a data folder, its own backups included.
pub fn databases(root: &Path) -> Result<Vec<PathBuf>, CoreError> {
    fn walk(folder: &Path, deep: bool, found: &mut Vec<PathBuf>) -> Result<(), CoreError> {
        let entries = match std::fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error("read", folder, &error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| io_error("read", folder, &error))?;
            let kind = entry
                .file_type()
                .map_err(|error| io_error("read", folder, &error))?;
            let path = entry.path();
            if kind.is_dir() && deep {
                walk(&path, true, found)?;
            }
            let named = path
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| matches!(extension, "sqlite" | "sqlite3" | "db"));
            if kind.is_file() && named {
                found.push(path);
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(root, false, &mut found)?;
    for folder in FOLDERS {
        walk(&root.join(folder), true, &mut found)?;
    }
    found.sort();
    Ok(found)
}

/// What a move to another form did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Converted {
    pub changed: usize,
    pub unchanged: usize,
    /// The databases that keep their old form, each with the reason.
    pub failed: Vec<(PathBuf, String)>,
}

/// Moves every database of an opened data folder to the form that its key file asks for.
///
/// Run it before any store of the folder is open. It can stop at any point and be run again: each
/// file's first bytes say whether it is done. One damaged database does not hold up the others.
pub fn convert_all(vault: &Vault) -> Result<Converted, CoreError> {
    let mut report = Converted::default();
    for path in databases(vault.root())? {
        match convert(&path, vault) {
            Ok(true) => report.changed += 1,
            Ok(false) => report.unchanged += 1,
            Err(error) => report.failed.push((path, error.to_string())),
        }
    }
    Ok(report)
}

/// The databases that can still be read without a key.
pub fn plain_databases(root: &Path) -> Result<Vec<PathBuf>, CoreError> {
    let mut plain = Vec::new();
    for path in databases(root)? {
        match super::open_read_only(&path) {
            Ok(conn) if header_of(&conn)? == Header::Plain => plain.push(path),
            Ok(_) | Err(CoreError::Locked(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(plain)
}

/// Replaces what is in the database at `live` with what is in `source`, in the form `live` has.
pub(super) fn replace_content(
    source: &Path,
    live: &Path,
    patience: Duration,
) -> Result<(), CoreError> {
    let mut target = super::open_read_write(live)?;
    let from = super::open_read_only(source)?;
    if is_sealed(&target) == is_sealed(&from) {
        return copy_pages(&from, &mut target, patience);
    }
    drop(from);
    let staged = beside(live, ".incoming");
    let vault = registry::open_for(live);
    let form = match (&vault, is_sealed(&target)) {
        (Some(vault), true) => Form::Sealed(vault),
        (None, true) => return Err(unknown_key(live)),
        (_, false) => Form::Plain,
    };
    copy_database(source, &staged, &form)?;
    let copied =
        super::open_read_only(&staged).and_then(|from| copy_pages(&from, &mut target, patience));
    remove_database(&staged)?;
    copied
}

/// Copies one open database over another page by page. Both must be plain or both encrypted.
pub fn copy_pages(
    from: &Connection,
    to: &mut Connection,
    patience: Duration,
) -> Result<(), CoreError> {
    use rusqlite::backup::{Backup, StepResult};
    let backup = Backup::new(from, to)?;
    let started = Instant::now();
    loop {
        match backup.step(-1)? {
            StepResult::Done => return Ok(()),
            _ if started.elapsed() >= patience => {
                return Err(CoreError::Runtime("Graph replacement timed out.".into()));
            }
            _ => std::thread::sleep(Duration::from_millis(25)),
        }
    }
}

#[cfg(test)]
mod tests;
