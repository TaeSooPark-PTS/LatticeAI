//! Finds damage that lies only in data SQLite can compute again, and computes it again.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::Connection;
use serde::Serialize;

use lattice_base::store::CoreError;

const MOST_FINDINGS: usize = 1000;

/// Where a store is damaged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StoreDamage {
    /// Indexes, rebuilt from their tables.
    pub indexes: BTreeSet<String>,
    /// Word indexes, rebuilt from the text they keep.
    pub word_indexes: BTreeSet<String>,
    /// Damage to the records themselves, which nothing here can recompute.
    pub records: Vec<String>,
}

impl StoreDamage {
    pub fn is_empty(&self) -> bool {
        self.indexes.is_empty() && self.word_indexes.is_empty() && self.records.is_empty()
    }
}

struct Layout {
    indexes: BTreeSet<String>,
    word_indexes: Vec<String>,
    tables: BTreeMap<String, Vec<String>>,
    roots: BTreeMap<i64, String>,
}

impl Layout {
    fn read(conn: &Connection) -> Result<Self, CoreError> {
        let mut layout = Self {
            indexes: BTreeSet::new(),
            word_indexes: Vec::new(),
            tables: BTreeMap::new(),
            roots: BTreeMap::new(),
        };
        let mut statement = conn.prepare(
            "SELECT type, name, rootpage, COALESCE(sql, ''), tbl_name FROM sqlite_master",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let (kind, name): (String, String) = (row.get(0)?, row.get(1)?);
            let root: Option<i64> = row.get(2)?;
            let sql: String = row.get(3)?;
            if kind == "index" {
                layout.indexes.insert(name.clone());
                layout
                    .tables
                    .entry(row.get(4)?)
                    .or_default()
                    .push(name.clone());
            } else if kind == "table" && root.is_some_and(|root| root > 0) {
                layout.tables.entry(name.clone()).or_default();
            }
            if kind == "table" && sql.to_ascii_lowercase().contains("using fts5") {
                layout.word_indexes.push(name.clone());
            }
            if let Some(root) = root.filter(|root| *root > 0) {
                layout.roots.insert(root, name);
            }
        }
        Ok(layout)
    }

    /// The word index a hidden table belongs to, unless it is the table that keeps the text.
    fn word_index_of(&self, table: &str) -> Option<&String> {
        self.word_indexes.iter().find(|name| {
            table
                .strip_prefix(name.as_str())
                .and_then(|rest| rest.strip_prefix('_'))
                .is_some_and(|part| part != "content")
        })
    }

    fn file(&self, message: &str, damage: &mut StoreDamage) {
        if let Some(name) = message
            .rsplit_once(" index ")
            .map(|(_, name)| name.trim())
            .filter(|name| self.indexes.contains(*name))
        {
            damage.indexes.insert(name.to_string());
            return;
        }
        if let Some(name) = self.word_indexes.iter().find(|name| {
            message.contains("FTS5 table") && message.ends_with(&format!(".{name}"))
                || message.starts_with("fts5:") && message.contains(&format!("\"{name}\""))
        }) {
            damage.word_indexes.insert(name.clone());
            return;
        }
        let tree = message
            .strip_prefix("Tree ")
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|root| root.parse::<i64>().ok())
            .and_then(|root| self.roots.get(&root));
        match tree {
            Some(name) if self.indexes.contains(name) => {
                damage.indexes.insert(name.clone());
            }
            Some(name) => match self.word_index_of(name) {
                Some(owner) => {
                    damage.word_indexes.insert(owner.clone());
                }
                None => damage.records.push(message.to_string()),
            },
            None => damage.records.push(message.to_string()),
        }
    }
}

fn check(conn: &Connection, table: Option<&str>) -> Result<Vec<String>, rusqlite::Error> {
    let within = table.map_or_else(|| MOST_FINDINGS.to_string(), quoted);
    let messages: Vec<String> = conn
        .prepare(&format!("PRAGMA integrity_check({within})"))?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(messages
        .iter()
        .flat_map(|message| message.lines())
        .map(str::trim)
        .filter(|line| *line != "ok" && !line.is_empty() && !line.starts_with("***"))
        .map(str::to_string)
        .collect())
}

/// Whether every record of a table can be read without the help of an index.
fn readable(conn: &Connection, table: &str) -> bool {
    let read = || -> Result<(), rusqlite::Error> {
        let mut statement =
            conn.prepare(&format!("SELECT * FROM {} NOT INDEXED", quoted(table)))?;
        let columns = statement.column_count();
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            for column in 0..columns {
                row.get_ref(column)?;
            }
        }
        Ok(())
    };
    read().is_ok()
}

/// Looks at one table after another, for damage so bad that one check of everything gives up.
fn narrow(conn: &Connection, layout: &Layout) -> StoreDamage {
    let mut damage = StoreDamage::default();
    for name in &layout.word_indexes {
        if check(conn, Some(name)).map_or(true, |messages| !messages.is_empty()) {
            damage.word_indexes.insert(name.clone());
        }
    }
    for (table, indexes) in &layout.tables {
        if layout.word_index_of(table).is_some() {
            continue;
        }
        match check(conn, Some(table)) {
            Ok(messages) => messages
                .iter()
                .for_each(|message| layout.file(message, &mut damage)),
            Err(_) if !indexes.is_empty() && readable(conn, table) => {
                damage.indexes.extend(indexes.iter().cloned());
            }
            Err(err) => damage.records.push(format!("{table}: {err}")),
        }
    }
    damage
}

/// Reads the whole store and sorts what is wrong by whether it can be computed again.
pub fn find_store_damage(conn: &Connection) -> Result<StoreDamage, CoreError> {
    let layout = match Layout::read(conn) {
        Ok(layout) => layout,
        Err(err) => {
            return Ok(StoreDamage {
                records: vec![err.to_string()],
                ..StoreDamage::default()
            })
        }
    };
    match check(conn, None) {
        Ok(messages) => {
            let mut damage = StoreDamage::default();
            for message in &messages {
                layout.file(message, &mut damage);
            }
            Ok(damage)
        }
        Err(err) => {
            let mut damage = narrow(conn, &layout);
            if damage.is_empty() {
                damage.records.push(err.to_string());
            }
            Ok(damage)
        }
    }
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

const SPARE: &str = "lattice_repair_spare";

/// Points an index at an empty tree, because SQLite cannot empty a tree it cannot read.
fn replant(conn: &Connection, index: &str) -> Result<(), CoreError> {
    let shares_its_tree: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master i JOIN sqlite_master t
          ON t.rootpage = i.rootpage AND t.type = 'table' WHERE i.type='index' AND i.name = ?1)",
        [index],
        |row| row.get(0),
    )?;
    if shares_its_tree {
        return Err(CoreError::InvalidRequest(format!(
            "{index} is the table itself and cannot be rebuilt"
        )));
    }
    let version: i64 = conn.query_row("PRAGMA schema_version", [], |row| row.get(0))?;
    conn.execute_batch(&format!(
        "PRAGMA writable_schema=ON;
         BEGIN IMMEDIATE;
         CREATE TABLE {SPARE}(a);
         CREATE INDEX {SPARE}_tree ON {SPARE}(a);"
    ))?;
    let moved = conn
        .execute(
            "UPDATE sqlite_master SET rootpage =
               (SELECT rootpage FROM sqlite_master WHERE name = ?2)
             WHERE type = 'index' AND name = ?1",
            [index, &format!("{SPARE}_tree")],
        )
        .and_then(|_| {
            conn.execute_batch(&format!(
                "DELETE FROM sqlite_master WHERE name = '{SPARE}_tree';
                 PRAGMA schema_version={};
                 COMMIT;",
                version.saturating_add(8)
            ))
        });
    if moved.is_err() && !conn.is_autocommit() {
        conn.execute_batch("ROLLBACK")?;
    }
    conn.execute_batch("PRAGMA writable_schema=RESET")?;
    moved?;
    conn.execute_batch(&format!("DROP TABLE {SPARE}"))?;
    Ok(())
}

/// Computes the damaged indexes again, then says what is still wrong.
///
/// Nothing else may have the store open, and the caller keeps a copy of it first.
pub fn rebuild_derived(
    conn: &mut Connection,
    damage: &StoreDamage,
) -> Result<StoreDamage, CoreError> {
    let mut replanted = false;
    for name in &damage.indexes {
        let again = format!("REINDEX {}", quoted(name));
        if conn.execute_batch(&again).is_err() {
            replant(conn, name)?;
            conn.execute_batch(&again)?;
            replanted = true;
        }
    }
    if replanted {
        conn.execute_batch("VACUUM")?;
    }
    let txn = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for name in &damage.word_indexes {
        if name == crate::node_terms::TERMS_TABLE {
            crate::node_terms::start_over(&txn)?;
            continue;
        }
        let name = quoted(name);
        txn.execute_batch(&format!("INSERT INTO {name}({name}) VALUES('rebuild')"))?;
    }
    txn.commit()?;
    find_store_damage(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(path: &std::path::Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "PRAGMA page_size=4096;
             CREATE TABLE notes(id INTEGER PRIMARY KEY, body TEXT NOT NULL);
             CREATE INDEX notes_by_body ON notes(body);
             CREATE TABLE tags(name TEXT PRIMARY KEY, weight INTEGER);
             CREATE VIRTUAL TABLE words USING fts5(body);
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<800)
             INSERT INTO notes SELECT i, 'note number ' || i FROM n;
             INSERT INTO words SELECT body FROM notes;
             INSERT INTO tags SELECT body, id FROM notes;",
        )
        .unwrap();
        conn
    }

    /// Overwrites the first page of a table or an index with noise.
    fn scramble(path: &std::path::Path, name: &str) {
        use std::io::{Seek, SeekFrom, Write};
        let conn = Connection::open(path).unwrap();
        let root: u64 = conn
            .query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = ?1",
                [name],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
            .try_into()
            .unwrap();
        drop(conn);
        let mut file = std::fs::File::options().write(true).open(path).unwrap();
        file.seek(SeekFrom::Start((root - 1) * 4096 + 12)).unwrap();
        file.write_all(&[0xff; 512]).unwrap();
    }

    #[test]
    fn a_sound_store_has_no_damage() {
        let dir = tempfile::tempdir().unwrap();
        let conn = store(&dir.path().join("a.sqlite"));
        assert!(find_store_damage(&conn).unwrap().is_empty());
    }

    #[test]
    fn an_index_that_lost_rows_or_pages_is_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sqlite");
        drop(store(&path));
        scramble(&path, "notes_by_body");
        scramble(&path, "sqlite_autoindex_tags_1");
        let mut conn = Connection::open(&path).unwrap();
        let damage = find_store_damage(&conn).unwrap();
        assert!(damage.indexes.contains("notes_by_body"), "{damage:?}");
        assert_eq!(damage.indexes.len(), 2, "{damage:?}");
        assert!(damage.records.is_empty(), "{damage:?}");
        let left = rebuild_derived(&mut conn, &damage).unwrap();
        assert!(left.is_empty(), "{left:?}");
        let found: i64 = conn
            .query_row(
                "SELECT id FROM notes INDEXED BY notes_by_body WHERE body='note number 700'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, 700);
        let weight: i64 = conn
            .query_row(
                "SELECT weight FROM tags WHERE name='note number 9'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(weight, 9);
        assert!(conn
            .execute("INSERT INTO tags VALUES('note number 9', 1)", [])
            .is_err());
    }

    #[test]
    fn a_word_index_is_rebuilt_from_the_text_it_keeps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sqlite");
        let mut conn = store(&path);
        conn.execute_batch("DELETE FROM words_data WHERE id > 10")
            .unwrap();
        let damage = find_store_damage(&conn).unwrap();
        assert!(damage.word_indexes.contains("words"), "{damage:?}");
        assert!(damage.records.is_empty(), "{damage:?}");
        let left = rebuild_derived(&mut conn, &damage).unwrap();
        assert!(left.is_empty(), "{left:?}");
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM words WHERE words MATCH 'number'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits, 800);
    }

    #[test]
    fn damage_to_records_is_reported_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.sqlite");
        drop(store(&path));
        scramble(&path, "notes");
        let conn = Connection::open(&path).unwrap();
        assert!(!find_store_damage(&conn).unwrap().records.is_empty());
    }
}
