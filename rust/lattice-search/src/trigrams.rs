//! Answers a `LIKE '%text%'` over the nodes from the trigram index instead of from every node.
//!
//! An encrypted store decrypts each page that a query reads, so a question that walks a whole table
//! costs several times more there. The index only names candidates. The statement keeps its own
//! `LIKE`, so the answer stays the one that a full walk gives.

use rusqlite::Connection;

const SHORTEST: usize = 3;

/// The most candidates worth reading one by one.
///
/// When more nodes match, a walk from the newest node fills the answer sooner.
const FEW: i64 = 400;

/// How a statement over the nodes should look for its candidates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Candidates {
    /// The index cannot answer, so the statement reads the nodes.
    Unknown,
    /// Too many nodes match for the index to save any work.
    Many,
    /// At most a few nodes match this index expression.
    Few(String),
}

/// The index expression whose matches include every node that holds one of `texts`.
///
/// `None` for a text that is shorter than a trigram, or that `LIKE` reads as a pattern.
fn expression<'a>(texts: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut phrases = Vec::new();
    for text in texts {
        if text.chars().count() < SHORTEST || text.contains(['%', '_', '\0']) {
            return None;
        }
        phrases.push(format!("\"{}\"", text.replace('"', "\"\"")));
    }
    (!phrases.is_empty()).then(|| phrases.join(" OR "))
}

/// Whether the index has the three searched columns and an entry for each node of `nodes_table`.
fn covers(conn: &Connection, nodes_table: &str) -> bool {
    let table = match nodes_table {
        "kgv2_nodes" => "nodes_v2",
        other => other,
    };
    conn.prepare("SELECT title, summary, metadata FROM node_fts")
        .is_ok()
        && conn
            .query_row(
                &format!(
                    "SELECT (SELECT COUNT(*) FROM node_fts_docsize) = (SELECT COUNT(*) FROM {table})"
                ),
                [],
                |row| row.get(0),
            )
            .unwrap_or(false)
}

/// Whether the index names every node that holds `text`, so that no match means no such node.
pub(crate) fn answers(conn: &Connection, nodes_table: &str, text: &str) -> bool {
    expression([text]).is_some() && covers(conn, nodes_table)
}

/// Looks up which nodes can hold one of `texts` in their title, summary or metadata.
pub(crate) fn candidates<'a>(
    conn: &Connection,
    nodes_table: &str,
    texts: impl IntoIterator<Item = &'a str>,
) -> Candidates {
    let Some(expression) = expression(texts) else {
        return Candidates::Unknown;
    };
    let found = conn.query_row(
        "SELECT COUNT(*) FROM (SELECT 1 FROM node_fts WHERE node_fts MATCH ? LIMIT ?)",
        rusqlite::params![expression, FEW + 1],
        |row| row.get::<_, i64>(0),
    );
    match found {
        Ok(count) if count > FEW => Candidates::Many,
        Ok(_) if covers(conn, nodes_table) => Candidates::Few(expression),
        Ok(_) | Err(_) => Candidates::Unknown,
    }
}

/// The index expression for the title and summary of the nodes that can hold `text`.
pub(crate) fn named_in_text(conn: &Connection, nodes_table: &str, text: &str) -> Option<String> {
    let expression = expression([text])?;
    covers(conn, nodes_table).then(|| format!("{{title summary}} : {expression}"))
}
