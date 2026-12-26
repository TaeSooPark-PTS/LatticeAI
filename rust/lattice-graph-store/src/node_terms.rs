//! A word index over the nodes that knows Korean particles, endings and compounds.
//!
//! `node_fts` finds a query as it was typed. This index holds the analyzed words of every node,
//! so `출장비를 정산하려면` finds a node that says `출장비정산 절차`. Triggers only mark a node as
//! waiting; [`catch_up`] then indexes it, normally in the same transaction, because
//! [`crate::graph_write::GraphWriter::write_txn`] calls it before every commit.

use std::collections::BTreeSet;

use rusqlite::{Connection, Transaction};

use lattice_base::store::CoreError;

use crate::bm25_stats::{extract_doc_field_strings, extract_query_terms, TermKind};

pub const TERMS_TABLE: &str = "node_terms";
pub const DOCS_TABLE: &str = "node_term_docs";

/// Names the rules that produced a row, so that a change of the rules indexes every node again.
const RULES: u32 = 1_000 + lattice_text::korean::ANALYZER_VERSION;
const WAITING: u32 = 0;

/// Nodes indexed inside the transaction that wrote them. The rest waits for the upkeep.
pub const PER_COMMIT: usize = 256;

const TABLES_SQL: &str = "
    CREATE TABLE IF NOT EXISTS node_term_docs (
      doc INTEGER PRIMARY KEY,
      node_id TEXT NOT NULL UNIQUE,
      rules INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_node_term_docs_rules ON node_term_docs(rules, doc);
    CREATE VIRTUAL TABLE IF NOT EXISTS node_terms USING fts5(
      title, tags, body,
      content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 0'
    );
";

const TRIGGERS: [(&str, &str); 3] = [
    (
        "node_terms_ai",
        "CREATE TRIGGER node_terms_ai AFTER INSERT ON nodes BEGIN \
         INSERT INTO node_term_docs(node_id, rules) VALUES (NEW.id, 0) \
         ON CONFLICT(node_id) DO UPDATE SET rules = 0; END",
    ),
    (
        "node_terms_au",
        "CREATE TRIGGER node_terms_au AFTER UPDATE ON nodes \
         WHEN OLD.title IS NOT NEW.title OR OLD.summary IS NOT NEW.summary \
         OR OLD.metadata_json IS NOT NEW.metadata_json BEGIN \
         INSERT INTO node_term_docs(node_id, rules) VALUES (NEW.id, 0) \
         ON CONFLICT(node_id) DO UPDATE SET rules = 0; END",
    ),
    (
        "node_terms_ad",
        "CREATE TRIGGER node_terms_ad AFTER DELETE ON nodes BEGIN \
         DELETE FROM node_terms WHERE rowid = \
         (SELECT doc FROM node_term_docs WHERE node_id = OLD.id); \
         DELETE FROM node_term_docs WHERE node_id = OLD.id; END",
    ),
];

/// Reports whether a trigger is exactly one this version installs, by name and by body.
pub fn is_term_trigger(name: &str, sql: &str) -> bool {
    TRIGGERS
        .iter()
        .any(|(known, body)| *known == name && *body == sql)
}

/// Creates the index and marks the nodes it has not seen as waiting.
pub fn ensure_schema(txn: &Transaction<'_>) -> Result<(), CoreError> {
    txn.execute_batch(TABLES_SQL)?;
    for (name, sql) in TRIGGERS {
        let current = crate::graph_write::seal::object_sql(txn, "trigger", name)?;
        if current.as_deref() != Some(sql) {
            txn.execute_batch(&format!("DROP TRIGGER IF EXISTS {name}; {sql};"))?;
        }
    }
    txn.execute(
        "INSERT INTO node_term_docs(node_id, rules) SELECT id, 0 FROM nodes n \
         WHERE NOT EXISTS (SELECT 1 FROM node_term_docs d WHERE d.node_id = n.id)",
        [],
    )?;
    Ok(())
}

/// Reports whether the store has this index.
pub fn exists(conn: &Connection) -> bool {
    conn.prepare_cached("SELECT 1 FROM sqlite_master WHERE type='table' AND name='node_term_docs'")
        .and_then(|mut statement| statement.exists([]))
        .unwrap_or(false)
}

/// Nodes whose words are not indexed yet, or were indexed by other rules.
pub fn waiting(conn: &Connection) -> Result<usize, CoreError> {
    if !exists(conn) {
        return Ok(0);
    }
    let count: i64 = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM node_term_docs WHERE rules < ?1) \
              + (SELECT COUNT(*) FROM node_term_docs WHERE rules > ?1)",
        [RULES],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or_default())
}

struct Waiting {
    doc: i64,
    title: Option<String>,
    summary: Option<String>,
    metadata: Option<String>,
}

/// Indexes up to `limit` waiting nodes, the newest first, and returns how many it indexed.
pub fn catch_up(txn: &Transaction<'_>, limit: usize) -> Result<usize, CoreError> {
    if limit == 0 || !exists(txn) {
        return Ok(0);
    }
    let mut done = 0;
    for range in ["rules = ?1", "rules > ?1 AND rules < ?2", "rules > ?2"] {
        let left = limit - done;
        if left == 0 {
            break;
        }
        let batch: Vec<Waiting> = txn
            .prepare_cached(&format!(
                "SELECT d.doc, n.title, n.summary, n.metadata_json FROM node_term_docs d \
                 LEFT JOIN nodes n ON n.id = d.node_id \
                 WHERE {range} ORDER BY d.doc DESC LIMIT ?3"
            ))?
            .query_map(
                rusqlite::params![WAITING, RULES, i64::try_from(left).unwrap_or(i64::MAX)],
                |row| {
                    Ok(Waiting {
                        doc: row.get(0)?,
                        title: row.get(1)?,
                        summary: row.get(2)?,
                        metadata: row.get(3)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        for node in &batch {
            index(txn, node)?;
        }
        done += batch.len();
    }
    Ok(done)
}

fn index(txn: &Transaction<'_>, node: &Waiting) -> Result<(), CoreError> {
    let fields = extract_doc_field_strings(
        None,
        node.title.as_deref(),
        node.summary.as_deref(),
        node.metadata.as_deref(),
    );
    txn.prepare_cached("DELETE FROM node_terms WHERE rowid = ?1")?
        .execute([node.doc])?;
    txn.prepare_cached("INSERT INTO node_terms(rowid, title, tags, body) VALUES (?1, ?2, ?3, ?4)")?
        .execute(rusqlite::params![
            node.doc,
            words(&fields.title_str).join(" "),
            words(&fields.tags_headings_str).join(" "),
            words(&fields.body_str).join(" "),
        ])?;
    txn.prepare_cached("UPDATE node_term_docs SET rules = ?2 WHERE doc = ?1")?
        .execute(rusqlite::params![node.doc, RULES])?;
    Ok(())
}

/// The words of a text as the index stores them: stems and the nouns inside compounds.
pub fn words(text: &str) -> Vec<String> {
    extract_query_terms(text)
        .into_iter()
        .filter(|term| matches!(term.kind, TermKind::Word | TermKind::Part))
        .map(|term| term.token)
        .filter(|token| token.chars().all(char::is_alphanumeric))
        .collect()
}

/// The search expression for a question, or `None` when it holds no word to look for.
pub fn expression(query: &str) -> Option<String> {
    let mut seen = BTreeSet::new();
    let quoted: Vec<String> = words(query)
        .into_iter()
        .filter(|word| seen.insert(word.clone()))
        .map(|word| format!("\"{word}\""))
        .collect();
    (!quoted.is_empty()).then(|| quoted.join(" OR "))
}

/// Empties a damaged index and marks every node as waiting.
///
/// The index keeps no text of its own, so SQLite cannot rebuild it in place.
pub fn start_over(txn: &Transaction<'_>) -> Result<(), CoreError> {
    txn.execute_batch(&format!("DROP TABLE IF EXISTS {TERMS_TABLE}"))?;
    txn.execute_batch(TABLES_SQL)?;
    txn.execute(
        "UPDATE node_term_docs SET rules = ?1 WHERE rules <> ?1",
        [WAITING],
    )?;
    catch_up(txn, usize::MAX)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lattice_base::store::Store;
    use lattice_store_api::graph::NodeSpec;

    use super::*;
    use crate::graph_write::GraphWriter;

    fn graph() -> (tempfile::TempDir, GraphWriter) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
        let graph = GraphWriter::open(store, dir.path().join("blobs")).unwrap();
        (dir, graph)
    }

    fn add(graph: &GraphWriter, id: &str, title: &str, summary: &str) {
        let node = NodeSpec {
            id: id.into(),
            node_type: "Document".into(),
            title: title.into(),
            summary: summary.into(),
            ..NodeSpec::default()
        };
        graph.upsert_nodes(&[node]).unwrap();
    }

    fn found(graph: &GraphWriter, query: &str) -> Vec<String> {
        let expression = expression(query).unwrap();
        graph
            .store()
            .with_read_conn(|conn| {
                Ok(conn
                    .prepare(
                        "SELECT d.node_id FROM node_terms JOIN node_term_docs d \
                         ON d.doc = node_terms.rowid WHERE node_terms MATCH ?1 ORDER BY rank",
                    )?
                    .query_map([expression], |row| row.get(0))?
                    .collect::<Result<Vec<String>, _>>()?)
            })
            .unwrap()
    }

    #[test]
    fn a_node_is_found_by_another_written_form_as_soon_as_it_is_saved() {
        let (_dir, graph) = graph();
        add(&graph, "trip", "출장비정산 절차", "영수증을 첨부합니다");
        add(&graph, "leave", "휴가 규정", "연차는 15일입니다");
        assert_eq!(found(&graph, "출장비를 정산하려면"), ["trip"]);
        assert_eq!(found(&graph, "휴가가 며칠인가요"), ["leave"]);
    }

    #[test]
    fn changes_and_deletions_reach_the_index() {
        let (_dir, graph) = graph();
        add(&graph, "a", "휴가 규정", "연차");
        add(&graph, "a", "보안정책", "비밀번호는 분기마다 바꿉니다");
        assert_eq!(found(&graph, "보안에서"), ["a"]);
        assert!(found(&graph, "휴가는").is_empty());
        graph
            .write_txn(|txn| Ok(txn.execute("DELETE FROM nodes WHERE id = 'a'", [])?))
            .unwrap();
        assert!(found(&graph, "보안에서").is_empty());
        let rows = |table: &str| {
            graph
                .store()
                .with_read_conn(|conn| {
                    Ok(
                        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                            row.get::<_, i64>(0)
                        })?,
                    )
                })
                .unwrap()
        };
        assert_eq!(rows("node_term_docs"), 0);
        assert_eq!(rows("node_terms_docsize"), 0);
    }

    #[test]
    fn nodes_indexed_by_other_rules_are_indexed_again() {
        let (_dir, graph) = graph();
        add(&graph, "a", "휴가 규정", "연차");
        for other in [WAITING, RULES - 1, RULES + 1] {
            graph
                .store()
                .with_write_conn(|conn| {
                    conn.execute("UPDATE node_term_docs SET rules = ?1", [other])?;
                    conn.execute("DELETE FROM node_terms WHERE rowid > 0", [])?;
                    assert_eq!(waiting(conn)?, 1);
                    Ok(())
                })
                .unwrap();
            graph.write_txn(|_| Ok(())).unwrap();
            assert_eq!(found(&graph, "휴가는"), ["a"]);
        }
    }

    #[test]
    fn a_store_from_before_the_index_is_filled_in_when_it_opens() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("graph.sqlite")).unwrap());
        let blobs = dir.path().join("blobs");
        let graph = GraphWriter::open(Arc::clone(&store), &blobs).unwrap();
        add(&graph, "a", "휴가 규정", "연차");
        store
            .with_write_conn(|conn| {
                conn.execute_batch(
                    "DROP TRIGGER node_terms_ai; DROP TRIGGER node_terms_au;
                     DROP TRIGGER node_terms_ad; DROP TABLE node_terms; DROP TABLE node_term_docs;",
                )?;
                Ok(())
            })
            .unwrap();
        let graph = GraphWriter::open(store, &blobs).unwrap();
        assert_eq!(found(&graph, "휴가는"), ["a"]);
    }

    #[test]
    fn a_question_without_a_word_has_no_expression() {
        assert_eq!(expression("어떻게 알려줘?"), None);
        assert_eq!(
            expression("보안정책은").as_deref(),
            Some("\"보안정책\" OR \"보안\" OR \"정책\"")
        );
    }
}
