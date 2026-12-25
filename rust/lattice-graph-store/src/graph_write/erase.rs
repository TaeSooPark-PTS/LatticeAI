//! Erasing a whole workspace from the graph, together with everything derived from it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use lattice_base::store::erase::{erase_rows, rows_left, without_trace};
use lattice_base::store::CoreError;
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::seal::object_sql;
use super::GraphWriter;

/// Columns that say which node a row was made from.
const NODE_COLUMNS: &str = "('node_id', 'source_node', 'graph_node_id', 'item_id')";

/// Rows that name neither a workspace nor a node, only the row above them.
const BELOW: &[(&str, &str, &str)] = &[
    ("task_spec_revisions", "spec_id", "task_specs"),
    ("task_spec_events", "spec_id", "task_specs"),
    ("decision_outcomes", "decision_id", "decision_records"),
];

/// These refuse or slow down a delete. They are put back before the transaction ends.
const SET_ASIDE: &[&str] = &[
    "decision_records_no_delete",
    "decision_outcomes_no_delete",
    "node_fts_ad",
];

const COLLECT: &str = "
    CREATE TEMP TABLE IF NOT EXISTS erased_nodes(id TEXT PRIMARY KEY) WITHOUT ROWID;
    CREATE TEMP TABLE IF NOT EXISTS erased_near(id TEXT PRIMARY KEY) WITHOUT ROWID;
    DELETE FROM temp.erased_nodes;
    DELETE FROM temp.erased_near;";

const WORKSPACE_OF: &str = "COALESCE(
    (SELECT workspace_id FROM nodes_v2 WHERE id = n.id),
    CASE WHEN json_valid(n.metadata_json) THEN json_extract(n.metadata_json, '$.workspace_id') END,
    (SELECT workspace_id FROM ingestion_provenance WHERE node_id = n.id LIMIT 1))";

/// What was erased.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ErasedWorkspace {
    pub nodes: usize,
    pub rows: usize,
    pub files: usize,
    /// The conversations that belonged to it. Other stores know them by these ids.
    pub conversations: BTreeSet<String>,
}

fn has(txn: &Connection, table: &str) -> Result<bool, CoreError> {
    Ok(object_sql(txn, "table", table)?.is_some())
}

fn texts(txn: &Transaction<'_>, sql: &str, with: &[&str]) -> Result<Vec<String>, CoreError> {
    let found = txn
        .prepare(sql)?
        .query_map(rusqlite::params_from_iter(with), |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(found)
}

fn set_aside(txn: &Transaction<'_>) -> Result<Vec<String>, CoreError> {
    let mut kept = Vec::new();
    for name in SET_ASIDE {
        if let Some(sql) = object_sql(txn, "trigger", name)? {
            txn.execute_batch(&format!("DROP TRIGGER {name}"))?;
            kept.push(sql);
        }
    }
    Ok(kept)
}

/// Finds the nodes of the workspace, what was cut from them, and their neighbours without one.
fn collect(txn: &Transaction<'_>, workspace: &str) -> Result<usize, CoreError> {
    txn.execute_batch(COLLECT)?;
    txn.execute(
        &format!(
            "INSERT OR IGNORE INTO temp.erased_nodes
             SELECT id FROM nodes_v2 WHERE workspace_id = ?1
             UNION SELECT n.id FROM nodes AS n WHERE {WORKSPACE_OF} = ?1"
        ),
        params![workspace],
    )?;
    let parts = format!(
        "INSERT OR IGNORE INTO temp.erased_nodes
         SELECT n.id FROM nodes AS n
         WHERE CASE WHEN json_valid(n.metadata_json)
                    THEN json_extract(n.metadata_json, '$.source_node') END
               IN (SELECT id FROM temp.erased_nodes)
           AND COALESCE({WORKSPACE_OF}, ?1) = ?1"
    );
    while txn.execute(&parts, params![workspace])? > 0 {}
    txn.execute(
        &format!(
            "INSERT OR IGNORE INTO temp.erased_near
             SELECT n.id FROM nodes AS n WHERE n.id IN (
                 SELECT to_node FROM edges
                     WHERE from_node IN (SELECT id FROM temp.erased_nodes)
                 UNION SELECT from_node FROM edges
                     WHERE to_node IN (SELECT id FROM temp.erased_nodes))
             AND n.id NOT IN (SELECT id FROM temp.erased_nodes) AND {WORKSPACE_OF} IS NULL"
        ),
        [],
    )?;
    Ok(
        txn.query_row("SELECT COUNT(*) FROM temp.erased_nodes", [], |row| {
            row.get::<_, i64>(0)
        })? as usize,
    )
}

/// Deletes the collected nodes and all rows that were made from them.
fn erase_nodes(txn: &Transaction<'_>) -> Result<usize, CoreError> {
    const ERASED: &str = "(SELECT id FROM temp.erased_nodes)";
    let mut gone = 0;
    for (table, columns) in [
        ("edges", &["from_node", "to_node"][..]),
        ("edges_v2", &["source", "target"]),
    ] {
        for column in columns {
            gone += txn.execute(
                &format!("DELETE FROM {table} WHERE {column} IN {ERASED}"),
                [],
            )?;
        }
    }
    let named: Vec<(String, String)> = txn
        .prepare(&format!(
            "SELECT t.name, c.name FROM pragma_table_list AS t, pragma_table_info(t.name) AS c
             WHERE t.schema = 'main' AND t.type IN ('table', 'virtual')
               AND c.name IN {NODE_COLUMNS} AND t.name <> 'node_term_docs'"
        ))?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (table, column) in named {
        gone += txn.execute(
            &format!("DELETE FROM \"{table}\" WHERE \"{column}\" IN {ERASED}"),
            [],
        )?;
    }
    for table in ["nodes", "nodes_v2"] {
        gone += txn.execute(&format!("DELETE FROM {table} WHERE id IN {ERASED}"), [])?;
    }
    Ok(gone)
}

/// Takes the neighbours that only the erased nodes pointed to.
fn next_orphans(txn: &Transaction<'_>) -> Result<usize, CoreError> {
    txn.execute_batch(
        "DELETE FROM temp.erased_nodes;
         INSERT INTO temp.erased_nodes SELECT id FROM temp.erased_near AS near
         WHERE NOT EXISTS (SELECT 1 FROM edges WHERE from_node = near.id)
           AND NOT EXISTS (SELECT 1 FROM edges WHERE to_node = near.id)
           AND NOT EXISTS (SELECT 1 FROM chunks WHERE source_node = near.id)
           AND NOT EXISTS (SELECT 1 FROM ingestion_provenance WHERE node_id = near.id);
         DELETE FROM temp.erased_near;",
    )?;
    Ok(
        txn.query_row("SELECT COUNT(*) FROM temp.erased_nodes", [], |row| {
            row.get::<_, i64>(0)
        })? as usize,
    )
}

/// Files that were stored for the collected nodes.
fn files_of(txn: &Transaction<'_>) -> Result<Vec<String>, CoreError> {
    texts(
        txn,
        "SELECT DISTINCT json_extract(metadata_json, '$.blob_path') FROM nodes
         WHERE id IN (SELECT id FROM temp.erased_nodes) AND json_valid(metadata_json)
           AND json_extract(metadata_json, '$.blob_path') IS NOT NULL",
        &[],
    )
}

fn is_used(txn: &Transaction<'_>, file: &str) -> Result<bool, CoreError> {
    Ok(txn.query_row(
        "SELECT EXISTS(SELECT 1 FROM nodes WHERE json_valid(metadata_json)
             AND json_extract(metadata_json, '$.blob_path') = ?1)",
        params![file],
        |row| row.get(0),
    )?)
}

fn remove_file(folder: &Path, file: &str) -> Result<bool, CoreError> {
    let path = PathBuf::from(file);
    let inside = path.starts_with(folder)
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir);
    if !inside {
        return Ok(false);
    }
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(CoreError::Io(format!(
            "cannot delete a stored file: {error}"
        ))),
    }
}

/// Deletes the indexes that were computed over several workspaces at once. They are made again.
fn drop_mixed_indexes(txn: &Transaction<'_>) -> Result<(), CoreError> {
    if has(txn, "hnsw_snapshots")? {
        txn.execute("DELETE FROM hnsw_snapshots", [])?;
    }
    if has(txn, "bm25_head")? {
        txn.execute_batch(
            "DELETE FROM bm25_changes WHERE id NOT IN (SELECT id FROM nodes);
             UPDATE bm25_head SET lineage = hex(randomblob(16));",
        )?;
    }
    for index in ["node_fts", "node_terms"] {
        if has(txn, index)? {
            txn.execute_batch(&format!("INSERT INTO {index}({index}) VALUES('optimize')"))?;
        }
    }
    Ok(())
}

impl GraphWriter {
    /// Erases every node, conversation and record of `workspace`, and overwrites them on disk.
    ///
    /// The other workspaces keep theirs, also where a file was stored in both. The audit log
    /// keeps its entries, because each one is chained to the one before.
    pub fn erase_workspace(&self, workspace: &str) -> Result<ErasedWorkspace, CoreError> {
        let workspace = workspace.trim();
        if workspace.is_empty() || workspace == crate::DEFAULT_WORKSPACE_ID {
            return Err(CoreError::InvalidRequest(
                "the personal workspace cannot be erased".into(),
            ));
        }
        self.store.with_write_conn(|conn| {
            without_trace(conn, |conn| {
                self.commit(conn, |txn| self.erase_in(txn, workspace))
            })
        })
    }

    fn erase_in(
        &self,
        txn: &Transaction<'_>,
        workspace: &str,
    ) -> Result<ErasedWorkspace, CoreError> {
        let mut erased = ErasedWorkspace::default();
        let aside = set_aside(txn)?;
        erased.conversations = texts(
            txn,
            "SELECT DISTINCT conversation_id FROM conversation_messages
             WHERE workspace_id = ?1 AND conversation_id IS NOT NULL",
            &[workspace],
        )?
        .into_iter()
        .collect();
        for (table, column, above) in BELOW {
            if has(txn, table)? {
                erased.rows += txn.execute(
                    &format!(
                        "DELETE FROM {table} WHERE {column} IN
                         (SELECT {column} FROM {above} WHERE workspace_id = ?1)"
                    ),
                    params![workspace],
                )?;
            }
        }
        if has(txn, "decision_records")? {
            txn.execute(
                "DELETE FROM decision_records WHERE workspace_id = ?1",
                params![workspace],
            )?;
        }
        let mut found = collect(txn, workspace)?;
        let mut files = BTreeSet::new();
        let mut folders = BTreeSet::new();
        while found > 0 {
            erased.nodes += found;
            files.extend(files_of(txn)?);
            erased.conversations.extend(texts(
                txn,
                "SELECT DISTINCT json_extract(metadata_json, '$.conversation_id') FROM nodes
                 WHERE id IN (SELECT id FROM temp.erased_nodes) AND json_valid(metadata_json)
                   AND json_type(metadata_json, '$.conversation_id') = 'text'",
                &[],
            )?);
            folders.extend(texts(
                txn,
                "SELECT DISTINCT source_id FROM local_file_index
                 WHERE graph_node_id IN (SELECT id FROM temp.erased_nodes)",
                &[],
            )?);
            if has(txn, "graph_communities")? {
                txn.execute(
                    "DELETE FROM graph_communities WHERE EXISTS(
                         SELECT 1 FROM json_each(member_ids_json)
                         WHERE value IN (SELECT id FROM temp.erased_nodes))",
                    [],
                )?;
            }
            erased.rows += erase_nodes(txn)?;
            found = next_orphans(txn)?;
        }
        for folder in folders {
            erased.rows += txn.execute(
                "DELETE FROM knowledge_sources WHERE id = ?1
                 AND NOT EXISTS (SELECT 1 FROM local_file_index WHERE source_id = ?1)",
                params![folder],
            )?;
        }
        erased.rows += erase_rows(txn, workspace, &[])?;
        for sql in aside {
            txn.execute_batch(&sql)?;
        }
        drop_mixed_indexes(txn)?;
        txn.execute_batch("DROP TABLE temp.erased_nodes; DROP TABLE temp.erased_near;")?;
        // WHY: a stop before the commit leaves nodes without their file, and the next try takes them.
        for file in files {
            if !is_used(txn, &file)? && remove_file(&self.blob_dir, &file)? {
                erased.files += 1;
            }
        }
        Ok(erased)
    }

    /// How many records of `workspace` the graph still holds.
    pub fn workspace_left(&self, workspace: &str) -> Result<usize, CoreError> {
        self.store.with_read_conn(|conn| {
            let nodes: Option<i64> = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM nodes AS n WHERE {WORKSPACE_OF} = ?1"),
                    params![workspace],
                    |row| row.get(0),
                )
                .optional()?;
            let nodes = usize::try_from(nodes.unwrap_or(0)).unwrap_or(0);
            Ok(nodes + rows_left(conn, workspace)?)
        })
    }
}
