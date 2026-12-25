use std::sync::Arc;

use super::*;
use crate::store::{backup_database, open_read_only, open_read_write, restore_database, Store};

const NOW: &str = "2026-01-01T00:00:00Z";
const SECRET: &str = "the plum tree behind the station";

struct Folder {
    dir: tempfile::TempDir,
    code: Zeroizing<String>,
    vault: Arc<Vault>,
}

impl Drop for Folder {
    fn drop(&mut self) {
        registry::withdraw(self.dir.path());
    }
}

fn protected(dir: tempfile::TempDir) -> Folder {
    std::env::set_var(lattice_vault::device::KEYSTORE_ENV, "software");
    let made = Vault::create(dir.path(), NOW).unwrap();
    let vault = Arc::new(made.vault);
    registry::publish(&vault);
    Folder {
        dir,
        code: made.recovery_code,
        vault,
    }
}

/// A database with each kind of table and index that the app keeps.
fn fill(path: &Path) {
    let conn = open_read_write(path).unwrap();
    conn.execute_batch(
        "PRAGMA user_version=7; PRAGMA application_id=99;
         CREATE TABLE plain(text TEXT);
         CREATE TABLE numbered(id INTEGER PRIMARY KEY AUTOINCREMENT, text TEXT);
         CREATE TABLE named(name TEXT PRIMARY KEY, vector BLOB, score REAL,
             twice REAL GENERATED ALWAYS AS (score*2) VIRTUAL);
         CREATE TABLE bare(name TEXT PRIMARY KEY, text TEXT) WITHOUT ROWID;
         CREATE INDEX named_score ON named(score);
         CREATE VIRTUAL TABLE words USING fts5(name UNINDEXED, body, tokenize='trigram');
         CREATE VIRTUAL TABLE terms USING fts5(body, content='', contentless_delete=1);
         CREATE VIEW both AS SELECT name FROM named;
         CREATE TRIGGER added AFTER INSERT ON named BEGIN
             INSERT INTO plain VALUES(new.name); END;",
    )
    .unwrap();
    for n in 0..500 {
        let name = format!("{SECRET} {n}");
        conn.execute(
            "INSERT INTO named(name,vector,score) VALUES(?1,randomblob(900),?2)",
            params![name, f64::from(n)],
        )
        .unwrap();
        conn.execute("INSERT INTO numbered(text) VALUES(?1)", [&name])
            .unwrap();
        conn.execute("INSERT INTO bare VALUES(?1,'x')", [&name])
            .unwrap();
        conn.execute("INSERT INTO words VALUES(?1,?1)", [&name])
            .unwrap();
        conn.execute(
            "INSERT INTO terms(rowid,body) VALUES(?1,?2)",
            params![n + 1, name],
        )
        .unwrap();
    }
    conn.execute_batch("DELETE FROM plain WHERE rowid%3=0; DELETE FROM numbered WHERE id>490;")
        .unwrap();
}

fn check(path: &Path) {
    let conn = open_read_only(path).unwrap();
    let one = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(one("PRAGMA user_version"), 7);
    assert_eq!(one("PRAGMA application_id"), 99);
    assert_eq!(one("PRAGMA auto_vacuum"), 2);
    assert_eq!(one("SELECT count(*) FROM named WHERE twice=score*2"), 500);
    assert_eq!(one("SELECT max(rowid) FROM plain"), 500);
    assert_eq!(one("SELECT count(*) FROM plain WHERE rowid%3=0"), 0);
    assert_eq!(one("SELECT seq FROM sqlite_sequence"), 500);
    assert_eq!(
        one("SELECT count(*) FROM words WHERE words MATCH 'plum tree'"),
        500
    );
    assert_eq!(one("SELECT rowid FROM terms WHERE terms MATCH '499'"), 500);
    assert_eq!(one("SELECT count(*) FROM both"), 500);
    let mode: String = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

fn readable(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(readable(&path));
        } else {
            let bytes = std::fs::read(&path).unwrap();
            if [SECRET.as_bytes(), b"CREATE TABLE", b"SQLite format"]
                .iter()
                .any(|needle| bytes.windows(needle.len()).any(|part| part == *needle))
            {
                found.push(path);
            }
        }
    }
    found
}

fn page_check(path: &Path) -> String {
    connect_to_write(path)
        .unwrap()
        .query_row("PRAGMA cipher_hmac_algorithm", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn a_new_store_in_a_protected_folder_never_writes_readable_bytes() {
    let folder = protected(tempfile::tempdir().unwrap());
    let path = folder.dir.path().join("knowledge_graph.sqlite");
    fill(&path);
    let store = Store::open(&path).unwrap();
    store
        .with_write_txn(|txn| {
            txn.execute("INSERT INTO bare VALUES(?1,?1)", [SECRET])?;
            Ok(())
        })
        .unwrap();
    let sealed = store.with_read_conn(|conn| Ok(is_sealed(conn))).unwrap();
    assert!(sealed);
    assert_eq!(readable(folder.dir.path()), Vec::<PathBuf>::new());
    drop(store);
    check(&path);
    assert_eq!(page_check(&path), "HMAC_SHA256");
    assert_eq!(readable(folder.dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn an_existing_store_moves_with_every_row_and_back_again() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("knowledge_graph.sqlite");
    fill(&live);
    let old = dir.path().join("backups/pre-upgrade/old.sqlite");
    fill(&old);
    assert_eq!(readable(dir.path()).len(), 2);
    let folder = protected(dir);
    let moved = convert_all(&folder.vault).unwrap();
    assert_eq!((moved.changed, moved.unchanged), (2, 0));
    check(&live);
    check(&old);
    assert_eq!(page_check(&live), "HMAC_SHA256");
    assert_eq!(readable(folder.dir.path()), Vec::<PathBuf>::new());
    assert!(plain_databases(folder.dir.path()).unwrap().is_empty());
    assert_eq!(convert_all(&folder.vault).unwrap().changed, 0);

    folder.vault.set_intent(Intent::Remove).unwrap();
    assert_eq!(convert_all(&folder.vault).unwrap().changed, 2);
    registry::withdraw(folder.dir.path());
    folder.vault.remove().unwrap();
    check(&live);
    check(&old);
    assert_eq!(header_of_file(&live).unwrap(), Header::Plain);
}

#[test]
fn a_move_that_stopped_anywhere_goes_on_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("a.sqlite");
    let second = dir.path().join("b.sqlite");
    fill(&first);
    fill(&second);
    let folder = protected(dir);
    assert!(convert(&first, &folder.vault).unwrap());
    std::fs::write(
        beside(&second, UNFINISHED),
        &std::fs::read(&first).unwrap()[..9000],
    )
    .unwrap();
    let mut finished = vec![0; 512];
    finished.extend_from_slice(SECRET.as_bytes());
    std::fs::write(beside(&second, "-journal"), finished).unwrap();
    check(&first);
    check(&second);
    let moved = convert_all(&folder.vault).unwrap();
    assert_eq!((moved.changed, moved.unchanged), (1, 1));
    check(&first);
    check(&second);
    assert!(!beside(&second, UNFINISHED).exists());
    assert!(!beside(&second, "-journal").exists());
}

#[test]
fn a_store_in_use_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.sqlite");
    fill(&path);
    let folder = protected(dir);
    let user = open_read_write(&path).unwrap();
    user.execute_batch("BEGIN IMMEDIATE").unwrap();
    let refused = convert(&path, &folder.vault).unwrap_err().to_string();
    assert!(refused.contains("in use"), "{refused}");
    user.execute_batch("COMMIT").unwrap();
    drop(user);
    assert!(convert(&path, &folder.vault).unwrap());
    check(&path);
}

#[test]
fn a_locked_folder_gives_no_data_and_no_new_empty_store() {
    let folder = protected(tempfile::tempdir().unwrap());
    let path = folder.dir.path().join("knowledge_graph.sqlite");
    fill(&path);
    registry::withdraw(folder.dir.path());
    assert!(matches!(open_read_only(&path), Err(CoreError::Locked(_))));
    assert!(matches!(open_read_write(&path), Err(CoreError::Locked(_))));
    let new = folder.dir.path().join("new.sqlite");
    assert!(matches!(open_read_write(&new), Err(CoreError::Locked(_))));
    assert!(!new.exists());

    let again = Vault::open_with_code(folder.dir.path(), &folder.code).unwrap();
    registry::publish(&Arc::new(again));
    check(&path);
}

#[test]
fn a_key_change_moves_every_store_and_the_old_key_opens_none() {
    let folder = protected(tempfile::tempdir().unwrap());
    let path = folder.dir.path().join("knowledge_graph.sqlite");
    fill(&path);
    let Header::Other(old) = header_of_file(&path).unwrap() else {
        panic!("not encrypted")
    };
    let copy = std::fs::read(&path).unwrap();
    folder.vault.begin_key_change().unwrap();
    check(&path);
    assert_eq!(convert_all(&folder.vault).unwrap().changed, 1);
    folder.vault.finish_key_change().unwrap();
    check(&path);
    let kept = folder.dir.path().join("kept.sqlite");
    std::fs::write(&kept, copy).unwrap();
    assert!(folder.vault.database_key(&old).is_err());
    let refused = open_read_only(&kept).unwrap_err().to_string();
    assert!(refused.contains("key that is not here"), "{refused}");
}

#[test]
fn backups_from_before_and_after_protection_can_be_restored() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("knowledge_graph.sqlite");
    fill(&live);
    let outside = tempfile::tempdir().unwrap();
    let old = outside.path().join("old.sqlite");
    backup_database(&open_read_write(&live).unwrap(), &old).unwrap();
    assert_eq!(header_of_file(&old).unwrap(), Header::Plain);

    let folder = protected(dir);
    convert_all(&folder.vault).unwrap();
    let new = outside.path().join("new.sqlite");
    backup_database(&open_read_write(&live).unwrap(), &new).unwrap();
    assert!(matches!(header_of_file(&new).unwrap(), Header::Other(_)));
    for source in [&old, &new] {
        open_read_write(&live)
            .unwrap()
            .execute_batch("DELETE FROM named; DROP TABLE bare;")
            .unwrap();
        restore_database(source, &live).unwrap();
        check(&live);
        assert_eq!(readable(folder.dir.path()), Vec::<PathBuf>::new());
    }
}

#[test]
fn two_connections_that_create_one_file_agree_on_its_key() {
    let folder = protected(tempfile::tempdir().unwrap());
    let path = folder.dir.path().join("new.sqlite");
    let barrier = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        for n in 0..6 {
            let (path, barrier) = (&path, &barrier);
            scope.spawn(move || {
                barrier.wait();
                let conn = open_read_write(path).unwrap();
                conn.execute_batch(&format!("CREATE TABLE t{n}(x)"))
                    .unwrap();
            });
        }
    });
    let count: i64 = open_read_only(&path)
        .unwrap()
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 6);
}

#[test]
fn an_archive_image_is_plain_and_goes_back_encrypted() {
    let folder = protected(tempfile::tempdir().unwrap());
    let path = folder.dir.path().join("knowledge_graph.sqlite");
    fill(&path);
    let copy = folder.dir.path().join("copy.sqlite");
    backup_database(&open_read_write(&path).unwrap(), &copy).unwrap();
    let image = image(&copy).unwrap();
    assert!(image.starts_with(MAGIC));

    let elsewhere = tempfile::tempdir().unwrap();
    let plain = elsewhere.path().join("knowledge_graph.sqlite");
    place_image(&image, &plain).unwrap();
    assert_eq!(header_of_file(&plain).unwrap(), Header::Plain);
    let start = |path: &Path| {
        open_read_write(path)
            .unwrap()
            .query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))
            .unwrap();
    };
    start(&plain);
    check(&plain);

    let back = folder.dir.path().join("back.sqlite");
    place_image(&image, &back).unwrap();
    assert!(matches!(header_of_file(&back).unwrap(), Header::Other(_)));
    start(&back);
    check(&back);
    assert_eq!(readable(folder.dir.path()), Vec::<PathBuf>::new());

    let mut wrong = image.to_vec();
    wrong.truncate(5000);
    let broken = folder.dir.path().join("broken.sqlite");
    assert!(place_image(&wrong, &broken).is_err());
    assert!(place_image(b"not a database", &broken).is_err());
    assert!(!broken.exists());
}
