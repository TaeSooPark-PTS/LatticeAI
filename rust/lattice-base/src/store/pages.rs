//! An encrypted database as the pages it is made of, to copy one without a second file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lattice_vault::registry::{self, Protection};
use rusqlite::{params, Connection, OpenFlags};
use zeroize::Zeroizing;

use super::{sealed, CoreError, BUSY_TIMEOUT_MS};

/// The size of a page and how much of its end SQLite leaves alone, from the start of page 1.
fn layout(conn: &Connection) -> Result<(usize, usize), CoreError> {
    let first: Vec<u8> = conn.query_row(
        "SELECT substr(data,1,21) FROM sqlite_dbpage WHERE pgno=1",
        [],
        |row| row.get(0),
    )?;
    let &[.., high, low, _, _, unused] = first.as_slice() else {
        return Err(CoreError::Runtime("the database has no first page".into()));
    };
    let size = match u16::from_be_bytes([high, low]) {
        1 => 65536,
        size => usize::from(size),
    };
    Ok((size, usize::from(unused)))
}

/// The page that holds the locks of a file above 1 GiB. SQLite never reads or writes it.
fn lock_page(size: usize) -> u32 {
    u32::try_from(0x4000_0000 / size.max(1) + 1).unwrap_or(u32::MAX)
}

/// The pages that belong to nothing any more, with how many of their bytes still mean something.
/// What was deleted may stand on the rest.
fn free_pages(conn: &Connection, count: u32) -> Result<BTreeMap<u32, usize>, CoreError> {
    let mut statement = conn.prepare("SELECT data FROM sqlite_dbpage WHERE pgno=?1")?;
    let mut read = |page: u32| -> Result<Zeroizing<Vec<u8>>, CoreError> {
        Ok(Zeroizing::new(
            statement.query_row([page], |row| row.get(0))?,
        ))
    };
    let number = |page: &[u8], at: usize| {
        let bytes = page.get(at * 4..at * 4 + 4)?;
        Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    };
    let mut free = BTreeMap::new();
    let mut next = number(&read(1)?, 8).unwrap_or(0);
    while (2..=count).contains(&next) && !free.contains_key(&next) {
        let trunk = read(next)?;
        let held = number(&trunk, 1).unwrap_or(0) as usize;
        let leaves = (2..held.saturating_add(2)).map_while(|at| number(&trunk, at));
        free.extend(leaves.map(|leaf| (leaf, 0)));
        free.insert(next, held.saturating_add(2).saturating_mul(4));
        next = number(&trunk, 0).unwrap_or(0);
    }
    Ok(free)
}

/// The pages of a database as they were at one moment.
///
/// Whoever writes to the database goes on writing: its log keeps the old pages until this is
/// dropped.
pub struct PageSource {
    conn: Connection,
    size: usize,
    unused: usize,
    count: u32,
    free: BTreeMap<u32, usize>,
}

impl PageSource {
    /// Refuses a database that is not encrypted yet, because its pages have another layout.
    pub fn open(path: &Path) -> Result<Self, CoreError> {
        let conn = sealed::connect(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(Duration::from_millis(u64::from(BUSY_TIMEOUT_MS)))?;
        conn.execute_batch("PRAGMA trusted_schema=OFF; BEGIN;")?;
        let count = conn.query_row("SELECT count(*) FROM sqlite_dbpage", [], |row| row.get(0))?;
        let (size, unused) = layout(&conn)?;
        if unused == 0 {
            return Err(CoreError::Runtime(format!(
                "{} is not encrypted yet",
                path.display()
            )));
        }
        Ok(Self {
            free: free_pages(&conn, count)?,
            conn,
            size,
            unused,
            count,
        })
    }

    pub fn page_size(&self) -> usize {
        self.size
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    /// Hands out every page in order. The end of a page, where its seal was, is zero, so pages with
    /// the same content are the same. So is a page that belongs to nothing any more.
    pub fn for_each<E: From<CoreError>>(
        &self,
        mut each: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        let failed = |error: rusqlite::Error| E::from(CoreError::from(error));
        let mut statement = self
            .conn
            .prepare("SELECT data FROM sqlite_dbpage WHERE pgno=?1")
            .map_err(failed)?;
        let mut page = Zeroizing::new(vec![0u8; self.size]);
        let used = self.size - self.unused;
        for number in 1..=self.count {
            page.fill(0);
            let kept = self.free.get(&number).map_or(used, |kept| used.min(*kept));
            if number != lock_page(self.size) && kept > 0 {
                let mut rows = statement.query([number]).map_err(failed)?;
                let row = rows.next().map_err(failed)?;
                let data = row.map(|row| row.get_ref(0)).transpose().map_err(failed)?;
                let data = data.and_then(|data| data.as_blob().ok());
                let data = data.and_then(|data| data.get(..kept)).ok_or_else(|| {
                    E::from(CoreError::Runtime(format!("page {number} is missing")))
                })?;
                page[..kept].copy_from_slice(data);
            }
            each(&page)?;
        }
        Ok(())
    }
}

/// Writes pages from a [`PageSource`] to a new database in a protected folder.
pub struct PageSink {
    conn: Connection,
    path: PathBuf,
    size: usize,
    next: u32,
}

impl PageSink {
    pub fn create(path: &Path, page_size: usize) -> Result<Self, CoreError> {
        if !matches!(registry::protection_of(path), Protection::Open(_)) {
            return Err(CoreError::Runtime(format!(
                "{} is not in an opened, protected folder",
                path.display()
            )));
        }
        sealed::remove_database(path)?;
        sealed::private_file(path)?;
        let conn = sealed::connect_to_write(path)?;
        conn.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; BEGIN;",
        )?;
        let (size, _) = layout(&conn)?;
        if size != page_size {
            return Err(CoreError::Runtime(format!(
                "pages of {page_size} bytes do not fit a database with pages of {size}"
            )));
        }
        Ok(Self {
            conn,
            path: path.to_path_buf(),
            size,
            next: 1,
        })
    }

    pub fn write(&mut self, page: &[u8]) -> Result<(), CoreError> {
        if self.next != lock_page(self.size) {
            self.conn
                .prepare_cached("INSERT INTO sqlite_dbpage(pgno,data) VALUES(?1,?2)")?
                .execute(params![self.next, page])?;
        }
        self.next += 1;
        Ok(())
    }

    /// Stores the database and checks that every table and index in it is whole.
    pub fn finish(self) -> Result<(), CoreError> {
        self.conn.execute_batch("COMMIT;")?;
        self.conn.close().map_err(|(_, error)| error)?;
        let conn = sealed::connect_to_write(&self.path)?;
        let verdict: String = conn.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        if verdict != "ok" {
            return Err(sealed::differs(&verdict));
        }
        conn.close().map_err(|(_, error)| error)?;
        sealed::sync_file(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lattice_vault::Vault;

    use super::*;

    fn protected() -> (tempfile::TempDir, Arc<Vault>) {
        let folder = tempfile::tempdir().unwrap();
        std::env::set_var(lattice_vault::device::KEYSTORE_ENV, "software");
        let made = Vault::create(folder.path(), "now").unwrap();
        let vault = Arc::new(made.vault);
        registry::publish(&vault);
        (folder, vault)
    }

    fn pages(source: &PageSource) -> Vec<Vec<u8>> {
        let mut all = Vec::new();
        source
            .for_each(|page| {
                all.push(page.to_vec());
                Ok::<_, CoreError>(())
            })
            .unwrap();
        all
    }

    fn source_size(path: &Path) -> usize {
        PageSource::open(path).unwrap().page_size()
    }

    fn rows(path: &Path) -> (i64, Option<String>) {
        let conn = super::super::open_read_only(path).unwrap();
        conn.query_row("SELECT count(*), max(text) FROM note", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap()
    }

    #[test]
    fn a_copy_shows_one_moment_and_equal_pages_have_equal_bytes() {
        let (folder, _vault) = protected();
        let live = folder.path().join("live.sqlite");
        let conn = super::super::open_read_write(&live).unwrap();
        conn.execute_batch(
            "PRAGMA secure_delete=OFF;
             CREATE TABLE note(id INTEGER PRIMARY KEY, text TEXT);
             CREATE INDEX by_text ON note(text);
             CREATE VIRTUAL TABLE word USING fts5(text);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<4000)
             INSERT INTO note(text) SELECT printf('note %06d', i) FROM n;",
        )
        .unwrap();
        let source = PageSource::open(&live).unwrap();
        conn.execute("DELETE FROM note WHERE id>10", []).unwrap();
        let before = pages(&source);
        assert_eq!(before.len(), source.count() as usize);

        let copy = folder.path().join("copy.sqlite");
        let mut sink = PageSink::create(&copy, source.page_size()).unwrap();
        for page in &before {
            sink.write(page).unwrap();
        }
        sink.finish().unwrap();
        drop(source);
        assert_eq!(rows(&copy), (4000, Some("note 004000".into())));
        assert_eq!(rows(&live), (10, Some("note 000010".into())));
        assert_ne!(
            sealed::header_of_file(&copy).unwrap(),
            sealed::Header::Plain
        );

        let again = pages(&PageSource::open(&copy).unwrap());
        let same = before
            .iter()
            .zip(&again)
            .filter(|(one, other)| one == other);
        assert_eq!(same.count(), before.len() - 1);

        let after = pages(&PageSource::open(&live).unwrap());
        let shows = |pages: &[Vec<u8>], text: &[u8]| {
            let mut all = pages.iter();
            all.any(|page| page.windows(text.len()).any(|part| part == text))
        };
        assert!(shows(&before, b"note 003000") && shows(&after, b"note 000005"));
        assert!(
            after
                .iter()
                .filter(|page| page.iter().all(|byte| *byte == 0))
                .count()
                > 5
        );
        let cleaned = folder.path().join("cleaned.sqlite");
        let mut sink = PageSink::create(&cleaned, source_size(&live)).unwrap();
        for page in &after {
            sink.write(page).unwrap();
        }
        sink.finish().unwrap();
        assert_eq!(rows(&cleaned), (10, Some("note 000010".into())));
    }

    #[test]
    fn damaged_pages_and_an_open_folder_are_refused() {
        let (folder, _vault) = protected();
        let live = folder.path().join("live.sqlite");
        let conn = super::super::open_read_write(&live).unwrap();
        conn.execute_batch(
            "CREATE TABLE note(id INTEGER PRIMARY KEY, text TEXT);
             INSERT INTO note(text) VALUES (hex(zeroblob(9000)));",
        )
        .unwrap();
        let mut all = pages(&PageSource::open(&live).unwrap());
        all[1].fill(7);
        let mut sink = PageSink::create(&folder.path().join("copy.sqlite"), 4096).unwrap();
        for page in &all {
            sink.write(page).unwrap();
        }
        assert!(sink.finish().is_err());
        let open = tempfile::tempdir().unwrap();
        let plain = open.path().join("plain.sqlite");
        assert!(PageSink::create(&plain, 4096).is_err());
        super::super::open_read_write(&plain).unwrap();
        assert!(PageSource::open(&plain).is_err());
    }
}
