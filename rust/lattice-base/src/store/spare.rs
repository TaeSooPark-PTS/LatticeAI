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
