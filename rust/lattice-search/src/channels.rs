//! Runs the keyword, vector and graph channels of one hybrid query side by side.

use std::thread::{Scope, ScopedJoinHandle};

use lattice_base::store::{open_with_role, Access, CoreError, SqliteRole, SqliteTuneOptions};
use rusqlite::{Connection, MAIN_DB};
use serde_json::Value;

/// One retrieval channel: reads the store and returns its ranked matches.
pub type Channel<'a> = &'a (dyn Fn(&Connection) -> Result<Value, CoreError> + Sync);

/// The results of the three channels, in the order in which the fusion reads them.
pub struct ChannelResults {
    pub keyword: Value,
    pub vector: Value,
    pub graph: Value,
}

/// A second reader on the store behind `conn`.
///
/// There is none for a store that lives in memory, or while `conn` is inside a transaction,
/// because another connection would then read a different state.
fn sibling(conn: &Connection) -> Option<Connection> {
    if !conn.is_autocommit() {
        return None;
    }
    let path = conn.path().filter(|path| !path.is_empty())?;
    if conn.is_readonly(MAIN_DB).ok()? {
        let options = SqliteTuneOptions::for_role(SqliteRole::KnowledgeGraphRead);
        return open_with_role(std::path::Path::new(path), Access::Read, options).ok();
    }
    None
}

/// Runs each channel, two of them on readers of their own when the store allows it.
///
/// A channel that cannot get a reader or a thread runs on `conn`, so the results are the same
/// either way.
pub fn run(
    conn: &Connection,
    keyword: Channel<'_>,
    vector: Channel<'_>,
    graph: Channel<'_>,
) -> Result<ChannelResults, CoreError> {
    let keyword_reader = sibling(conn);
    let graph_reader = keyword_reader.as_ref().and_then(|_| sibling(conn));
    std::thread::scope(|threads| {
        let keyword_thread = start(threads, "lattice-search.keyword", keyword_reader, keyword);
        let graph_thread = start(threads, "lattice-search.graph", graph_reader, graph);
        let vector = vector(conn);
        let keyword = finish(keyword_thread, conn, keyword);
        let graph = finish(graph_thread, conn, graph);
        Ok(ChannelResults {
            keyword: keyword?,
            vector: vector?,
            graph: graph?,
        })
    })
}

type Answer = Result<Value, CoreError>;

fn start<'scope, 'env>(
    threads: &'scope Scope<'scope, 'env>,
    name: &str,
    reader: Option<Connection>,
    channel: Channel<'env>,
) -> Option<ScopedJoinHandle<'scope, Answer>> {
    let reader = reader?;
    std::thread::Builder::new()
        .name(name.into())
        .spawn_scoped(threads, move || channel(&reader))
        .ok()
}

fn finish(
    thread: Option<ScopedJoinHandle<'_, Answer>>,
    conn: &Connection,
    channel: Channel<'_>,
) -> Answer {
    match thread.map(ScopedJoinHandle::join) {
        Some(Ok(answer)) => answer,
        Some(Err(_)) => Err(CoreError::Runtime("a search channel stopped".into())),
        None => channel(conn),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Barrier;
    use std::thread::current;

    fn store(dir: &tempfile::TempDir) -> std::path::PathBuf {
        let path = dir.path().join("g.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(v); INSERT INTO t VALUES (7);")
            .unwrap();
        path
    }

    fn value(conn: &Connection) -> Result<Value, CoreError> {
        Ok(json!(conn
            .query_row("SELECT v FROM t", [], |row| row
                .get::<_, i64>(0))?))
    }

    #[test]
    fn a_stored_graph_is_searched_by_three_readers_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let conn = lattice_base::store::open_read_only(&store(&dir)).unwrap();
        let together = Barrier::new(3);
        let channel = |conn: &Connection| {
            together.wait();
            value(conn)
        };
        let results = run(&conn, &channel, &channel, &channel).unwrap();
        assert_eq!(
            [results.keyword, results.vector, results.graph],
            [json!(7), json!(7), json!(7)]
        );
    }

    #[test]
    fn a_store_in_memory_or_in_a_transaction_is_searched_on_its_own_connection() {
        let caller = current().id();
        let channel = |conn: &Connection| {
            assert_eq!(current().id(), caller);
            value(conn)
        };
        let memory = Connection::open_in_memory().unwrap();
        memory
            .execute_batch("CREATE TABLE t(v); INSERT INTO t VALUES (7);")
            .unwrap();
        run(&memory, &channel, &channel, &channel).unwrap();

        let dir = tempfile::tempdir().unwrap();
        let conn = lattice_base::store::open_read_only(&store(&dir)).unwrap();
        conn.execute_batch("BEGIN").unwrap();
        run(&conn, &channel, &channel, &channel).unwrap();
    }

    #[test]
    fn a_failing_channel_fails_the_query() {
        let dir = tempfile::tempdir().unwrap();
        let conn = lattice_base::store::open_read_only(&store(&dir)).unwrap();
        let broken = |_: &Connection| Err(CoreError::Runtime("broken".into()));
        assert!(run(&conn, &value, &value, &broken).is_err());
        assert!(run(&conn, &broken, &value, &value).is_err());
    }
}
