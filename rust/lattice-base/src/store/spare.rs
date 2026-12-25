//! Extra readers for a query that reads one store from several threads.
//!
//! A reader that was just opened has an empty page cache, so on an encrypted store it decrypts
//! again every page it reads. A query that needs a second reader borrows an idle one from the
//! pool that its own connection came from, with the pages that earlier queries left in it.

use std::cell::RefCell;
use std::ops::Deref;
use std::path::Path;
use std::sync::{Arc, Weak};

use rusqlite::{Connection, MAIN_DB};

use super::{open_with_role, Access, Pool, PooledConnection, SqliteRole, SqliteTuneOptions};

thread_local! {
    static LENDER: RefCell<Option<Weak<Pool>>> = const { RefCell::new(None) };
}

/// Names the pool whose connection the current thread works with, until it is dropped.
pub(super) struct Lending(Option<Weak<Pool>>);

impl Lending {
    pub(super) fn from(pool: &Arc<Pool>) -> Self {
        Self(LENDER.replace(Some(Arc::downgrade(pool))))
    }
}

impl Drop for Lending {
    fn drop(&mut self) {
        LENDER.replace(self.0.take());
    }
}

/// A second reader on a store, which goes back to its pool when it is dropped.
#[derive(Debug)]
pub struct SpareReader {
    conn: Option<Connection>,
    home: Option<(Weak<Pool>, u64)>,
}

impl SpareReader {
    /// Whether the reader came from a pool rather than being opened for this query.
    pub fn is_borrowed(&self) -> bool {
        self.home.is_some()
    }
}

impl Deref for SpareReader {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("the reader is held until drop")
    }
}

impl Drop for SpareReader {
    fn drop(&mut self) {
        let home = self
            .home
            .take()
            .and_then(|(pool, generation)| Some((pool.upgrade()?, generation)));
        if let Some((pool, generation)) = home {
            drop(PooledConnection {
                pool: &pool,
                conn: self.conn.take(),
                generation,
            });
        }
    }
}

/// A second reader on the store behind `conn`.
///
/// There is none for a store that lives in memory, for a connection that can write, or while
/// `conn` is inside a transaction, because another connection would then read a different state.
/// The last idle reader of a pool stays there for the next request.
pub fn spare_reader(conn: &Connection) -> Option<SpareReader> {
    if !conn.is_autocommit() || !conn.is_readonly(MAIN_DB).ok()? {
        return None;
    }
    let path = conn.path().filter(|path| !path.is_empty())?;
    let pool = LENDER.with_borrow(|lender| lender.as_ref().and_then(Weak::upgrade));
    if let Some(pool) = pool {
        if let Some((conn, generation)) = pool.spare(path) {
            return Some(SpareReader {
                conn: Some(conn),
                home: Some((Arc::downgrade(&pool), generation)),
            });
        }
    }
    let options = SqliteTuneOptions::for_role(SqliteRole::KnowledgeGraphRead);
    let conn = open_with_role(Path::new(path), Access::Read, options).ok()?;
    Some(SpareReader {
        conn: Some(conn),
        home: None,
    })
}

#[cfg(test)]
mod tests {
    use super::super::Store;
    use super::*;

    fn store(readers: usize) -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_with_sizes(&dir.path().join("brain.sqlite"), readers, 1).unwrap();
        store
            .with_write_txn(|txn| {
                Ok(txn.execute_batch("CREATE TABLE t(v); INSERT INTO t VALUES (7)")?)
            })
            .unwrap();
        (dir, store)
    }

    fn value(conn: &Connection) -> i64 {
        conn.query_row("SELECT v FROM t", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn a_query_borrows_idle_readers_and_leaves_the_last_one() {
        let (_dir, store) = store(4);
        for _ in 0..3 {
            store
                .with_read_conn(|conn| {
                    let readers: Vec<_> = (0..3).map(|_| spare_reader(conn).unwrap()).collect();
                    let borrowed: Vec<bool> =
                        readers.iter().map(SpareReader::is_borrowed).collect();
                    assert_eq!(borrowed, [true, true, false]);
                    assert!(readers.iter().all(|reader| value(reader) == 7));
                    store.with_read_conn(|other| {
                        assert_eq!(value(other), 7);
                        Ok(())
                    })
                })
                .unwrap();
        }
    }

    #[test]
    fn a_reader_from_before_a_restore_is_not_lent_again() {
        let (_dir, store) = store(3);
        store
            .with_read_conn(|conn| {
                let reader = spare_reader(conn).unwrap();
                assert!(reader.is_borrowed());
                store.bump_generation();
                drop(reader);
                assert!(!spare_reader(conn).unwrap().is_borrowed());
                Ok(())
            })
            .unwrap();
        store
            .with_read_conn(|conn| {
                assert_eq!(value(conn), 7);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_connection_of_another_store_gets_a_reader_of_its_own_store() {
        let (_dir, first) = store(4);
        let (_other, second) = store(4);
        second
            .with_write_txn(|txn| Ok(txn.execute("UPDATE t SET v = 8", [])?))
            .unwrap();
        first
            .with_read_conn(|outer| {
                second.with_read_conn(|inner| {
                    assert_eq!(value(&spare_reader(inner).unwrap()), 8);
                    let reader = spare_reader(outer).unwrap();
                    assert!(!reader.is_borrowed());
                    assert_eq!(value(&reader), 7);
                    Ok(())
                })?;
                assert!(spare_reader(outer).unwrap().is_borrowed());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_writer_and_a_store_in_memory_have_no_second_reader() {
        let (_dir, store) = store(2);
        store
            .with_write_txn(|txn| {
                assert!(spare_reader(txn).is_none());
                Ok(())
            })
            .unwrap();
        assert!(spare_reader(&Connection::open_in_memory().unwrap()).is_none());
    }
}
