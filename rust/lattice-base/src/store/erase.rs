//! Taking everything of one workspace out of a database, whatever tables it has.
//!
//! A table belongs to workspaces when it has a column that says so. New tables that follow this
//! are covered without being listed anywhere.

use rusqlite::{params, Connection};

use super::CoreError;

const COLUMNS: &str = "('workspace_id', 'workspace')";

/// The entries of these tables are chained by hash, so taking one out would break the rest.
const CHAINED: &[&str] = &["audit_events"];

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The tables that name a workspace in each row, with the column that does.
fn tables(conn: &Connection) -> Result<Vec<(String, String)>, CoreError> {
    let mut statement = conn.prepare(&format!(
        "SELECT t.name, c.name FROM pragma_table_list AS t, pragma_table_info(t.name) AS c
         WHERE t.schema = 'main' AND t.type = 'table' AND c.name IN {COLUMNS}
         ORDER BY t.name"
    ))?;
    let found = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<(String, String)>, _>>()?;
    Ok(found
        .into_iter()
        .filter(|(table, _)| !CHAINED.contains(&table.as_str()))
        .collect())
}

/// Deletes the rows of `workspace` in every table except those in `keep`.
pub fn erase_rows(conn: &Connection, workspace: &str, keep: &[&str]) -> Result<usize, CoreError> {
    let mut gone = 0;
    for (table, column) in tables(conn)? {
        if !keep.contains(&table.as_str()) {
            let (table, column) = (quoted(&table), quoted(&column));
            gone += conn.execute(
                &format!("DELETE FROM {table} WHERE {column} = ?1"),
                params![workspace],
            )?;
        }
    }
    Ok(gone)
}

/// How many rows still belong to `workspace`.
pub fn rows_left(conn: &Connection, workspace: &str) -> Result<usize, CoreError> {
    let mut left = 0;
    for (table, column) in tables(conn)? {
        let (table, column) = (quoted(&table), quoted(&column));
        let count: i64 = conn.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {column} = ?1"),
            params![workspace],
            |row| row.get(0),
        )?;
        left += usize::try_from(count).unwrap_or(0);
    }
    Ok(left)
}

/// Runs `work` on `conn` so that what it deletes is overwritten in the file and in the log.
pub fn without_trace<T>(
    conn: &mut Connection,
    work: impl FnOnce(&mut Connection) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    let before: i64 = conn.query_row("PRAGMA secure_delete", [], |row| row.get(0))?;
    conn.query_row("PRAGMA secure_delete=ON", [], |_| Ok(()))?;
    let outcome = work(conn);
    let after = if before == 0 { "OFF" } else { "ON" };
    conn.query_row(&format!("PRAGMA secure_delete={after}"), [], |_| Ok(()))?;
    let outcome = outcome?;
    // WHY: a reader can keep the log from being emptied now, and then the next checkpoint does it.
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rows_of_that_workspace_go() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE notes(workspace_id TEXT, text TEXT);
             CREATE TABLE \"odd \"\"name\"(workspace TEXT, text TEXT);
             CREATE TABLE audit_events(workspace_id TEXT);
             CREATE TABLE plain(text TEXT);
             CREATE VIRTUAL TABLE found USING fts5(workspace, text);
             INSERT INTO notes VALUES('team', 'a'), ('personal', 'b'), (NULL, 'c');
             INSERT INTO \"odd \"\"name\" VALUES('team', 'a'), ('personal', 'b');
             INSERT INTO audit_events VALUES('team');
             INSERT INTO plain VALUES('team');",
        )
        .unwrap();
        assert_eq!(rows_left(&conn, "team").unwrap(), 2);
        let gone = without_trace(&mut conn, |conn| erase_rows(conn, "team", &["notes"])).unwrap();
        assert_eq!(gone, 1);
        assert_eq!(erase_rows(&conn, "team", &[]).unwrap(), 1);
        assert_eq!(rows_left(&conn, "team").unwrap(), 0);
        assert_eq!(rows_left(&conn, "personal").unwrap(), 2);
        for (table, rows) in [("audit_events", 1), ("plain", 1), ("notes", 2)] {
            let count: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, rows, "{table}");
        }
    }
}
