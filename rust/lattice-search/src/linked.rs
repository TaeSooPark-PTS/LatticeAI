//! Chooses which edges a search over relationships has to read.
//!
//! The search keeps its own conditions, so each choice gives the answer that a walk over every
//! edge gives. Only the number of rows that are read differs.

use lattice_base::store::CoreError;
use rusqlite::{params, Connection};

use crate::trigrams;

/// The most nodes, or edges of one kind, that are worth looking up one by one.
pub(crate) const FEW: usize = 400;

const EDGES_PER_NODE: usize = 12;

/// The most different values of a column that are looked up one by one.
const DIFFERENT: usize = 1_000;

/// How the edges that hold a text are found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Edges {
    /// Every match is among these edges, given as a JSON list of ids.
    Among(String),
    /// So many edges match that a walk from the strongest edge fills the answer soon.
    Strongest,
    /// Nothing is known about the matches.
    Unknown,
}

fn json_list(ids: &[String]) -> String {
    serde_json::Value::from(ids).to_string()
}

fn ids(
    conn: &Connection,
    sql: &str,
    values: impl rusqlite::Params,
) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(values, |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Up to `most` nodes whose title or summary can hold `text`.
fn named(
    conn: &Connection,
    nodes_table: &str,
    text: &str,
    most: i64,
) -> Result<Vec<String>, CoreError> {
    if let Some(expression) = trigrams::named_in_text(conn, nodes_table, text) {
        return ids(
            conn,
            "SELECT node_id FROM node_fts WHERE node_fts MATCH ? LIMIT ?",
            params![expression, most],
        );
    }
    ids(
        conn,
        &format!("SELECT id FROM {nodes_table} WHERE title LIKE ?1 OR summary LIKE ?1 LIMIT ?2"),
        params![format!("%{text}%"), most],
    )
}

/// Up to `most` edges whose `column` holds `text`.
///
/// Many edges share a few types and a few details, so each different value is looked at once.
fn valued(
    conn: &Connection,
    column: &str,
    text: &str,
    most: i64,
) -> Result<Vec<String>, CoreError> {
    let like = format!("%{text}%");
    let values = ids(
        conn,
        &format!(
            "WITH RECURSIVE known(value) AS (
               SELECT MIN({column}) FROM edges_v2 WHERE {column} <> '{{}}'
               UNION ALL
               SELECT (SELECT MIN({column}) FROM edges_v2
                       WHERE {column} <> '{{}}' AND {column} > known.value)
               FROM known WHERE known.value IS NOT NULL
             )
             SELECT value FROM known WHERE value IS NOT NULL LIMIT ?"
        ),
        [DIFFERENT as i64 + 1],
    )?;
    if values.len() > DIFFERENT {
        return ids(
            conn,
            &format!(
                "SELECT id FROM edges_v2 WHERE {column} <> '{{}}' AND {column} LIKE ? LIMIT ?"
            ),
            params![like, most],
        );
    }
    ids(
        conn,
        &format!(
            "SELECT id FROM edges_v2 WHERE {column} <> '{{}}'
             AND {column} IN (SELECT value FROM json_each(?) WHERE value LIKE ?) LIMIT ?"
        ),
        params![json_list(&values), like, most],
    )
}

/// Finds which edges can hold `text` in their type or details, or in the title or summary of a
/// node at one of their ends.
///
/// `absent` says that no node holds the text, for a caller that has already looked.
pub(crate) fn holding(
    conn: &Connection,
    nodes_table: &str,
    edges_table: &str,
    text: &str,
    absent: bool,
    few: usize,
) -> Result<Edges, CoreError> {
    let pattern = text.contains(['%', '_', '\0']);
    if edges_table != "kgv2_edges" || pattern || text.chars().all(|c| "{}".contains(c)) {
        return Ok(Edges::Unknown);
    }
    let one_more = few as i64 + 1;
    let nodes = if absent {
        Vec::new()
    } else {
        named(conn, nodes_table, text, one_more)?
    };
    let most = few * EDGES_PER_NODE + 1;
    let mut edges = if nodes.is_empty() {
        Vec::new()
    } else {
        ids(
            conn,
            "SELECT id FROM edges_v2 WHERE source IN (SELECT value FROM json_each(?1))
             UNION ALL
             SELECT id FROM edges_v2 WHERE target IN (SELECT value FROM json_each(?1))
             LIMIT ?2",
            params![json_list(&nodes), most as i64],
        )?
    };
    if nodes.len() > few || edges.len() >= most {
        let enough = edges.len() > few;
        return Ok(if enough {
            Edges::Strongest
        } else {
            Edges::Unknown
        });
    }
    for column in ["legacy_type", "type", "metadata"] {
        let found = valued(conn, column, text, one_more)?;
        if found.len() > few {
            return Ok(Edges::Strongest);
        }
        edges.extend(found);
    }
    Ok(Edges::Among(json_list(&edges)))
}
