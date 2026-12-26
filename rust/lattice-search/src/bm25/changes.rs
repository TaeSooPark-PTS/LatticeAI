use std::path::Path;

use lattice_base::store::CoreError;
use lattice_graph_store::graph_write::GraphWriter;
use rusqlite::Connection;

const CHANGE_EVENTS: [(&str, &str); 4] = [
    ("INSERT", "NEW"),
    ("UPDATE", "OLD"),
    ("UPDATE", "NEW"),
    ("DELETE", "OLD"),
];

fn trigger_bodies(table: &str) -> [(String, String); 4] {
    CHANGE_EVENTS.map(|(event, reference)| {
        let name = format!("bm25_{table}_{event}_{reference}");
        let body = format!(
            "{name} AFTER {event} ON {table}
BEGIN
UPDATE bm25_head SET seq=seq+1 WHERE singleton=1;
INSERT INTO bm25_changes VALUES({reference}.id,(SELECT seq FROM bm25_head WHERE singleton=1)) ON CONFLICT(id) DO UPDATE SET seq=excluded.seq;
END"
        );
        (name, body)
    })
}

/// Reports whether a trigger is exactly one that `install` creates, by name and by body.
pub fn is_change_trigger(name: &str, sql: &str) -> bool {
    ["nodes", "nodes_v2"]
        .into_iter()
        .flat_map(trigger_bodies)
        .any(|(known, body)| known == name && sql == format!("CREATE TRIGGER {body}"))
}

pub fn install(graph: &GraphWriter) -> Result<(), CoreError> {
    graph.write_txn(|txn| install_on(txn))
}

/// Installs the change journal on a database file that was just restored.
///
/// The restored copy may come from a version without the journal, and the graph writer cannot be
/// used while the restore still holds the store for maintenance.
pub fn install_at(path: &Path) -> Result<(), CoreError> {
    let mut conn = lattice_base::store::open_read_write(path)?;
    let txn = conn.transaction()?;
    install_on(&txn)?;
    Ok(txn.commit()?)
}

pub(super) fn install_on(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS bm25_head(singleton INTEGER PRIMARY KEY CHECK(singleton=1),lineage TEXT NOT NULL,seq INTEGER NOT NULL);
INSERT OR IGNORE INTO bm25_head VALUES(1,hex(randomblob(16)),1);
CREATE TABLE IF NOT EXISTS bm25_changes(id TEXT PRIMARY KEY,seq INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS bm25_changes_seq ON bm25_changes(seq);")?;
    for table in ["nodes", "nodes_v2"] {
        if !conn.table_exists(None, table)? {
            continue;
        }
        for (_, body) in trigger_bodies(table) {
            conn.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS {body};"))?;
        }
    }
    Ok(())
}
pub(super) fn head(conn: &Connection) -> Result<(String, i64), CoreError> {
    if !conn.table_exists(None, "bm25_head")? {
        return Ok(Default::default());
    }
    let (mut lineage, seq): (String, i64) = conn.query_row(
        "SELECT lineage,seq FROM bm25_head WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if conn.table_exists(None, "graph_outbox")? {
        if let Some(id) = lattice_graph_store::graph_write::read_lineage(conn)? {
            lineage.push_str(&format!("{id:?}"))
        }
    }
    Ok((lineage, seq))
}

use super::scoring::{build_node_scope_sql, detect_nodes_v2_schema, CorpusLoadOptions};
use crate::service::Scope;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Rank(i64, i64, Reverse<u64>, Reverse<Option<String>>, String);

#[derive(Debug, Clone, Default)]
pub(super) struct Ranks {
    by_id: HashMap<String, Rank>,
    active: BTreeSet<Rank>,
    waiting: BTreeSet<Rank>,
}

impl Ranks {
    pub(super) fn update(
        &mut self,
        conn: &Connection,
        scope: &Scope,
        options: &CorpusLoadOptions,
        since: Option<i64>,
        dirty: &mut Vec<String>,
    ) -> Result<Vec<String>, CoreError> {
        let cap = options.max_rows.clamp(100, 20000) as usize;
        let mut parts = build_node_scope_sql(
            detect_nodes_v2_schema(conn)?,
            "n",
            scope,
            options.include_historical,
        );
        if let Some(seq) = since {
            parts
                .where_clause
                .push_str(if parts.where_clause.is_empty() {
                    " WHERE "
                } else {
                    " AND "
                });
            parts
                .where_clause
                .push_str("n.id IN (SELECT id FROM bm25_changes WHERE seq>?)");
            parts.params.push(seq.into());
        }
        let sql = format!(
            "SELECT {} FROM nodes n {} {}",
            parts.priority_fields, parts.join_clause, parts.where_clause
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(parts.params), |r| {
            let bits = r.get::<_, f64>(2)?.to_bits();
            let weight = if bits >> 63 == 0 {
                bits ^ (1 << 63)
            } else {
                !bits
            };
            Ok(Rank(
                r.get(0)?,
                r.get(1)?,
                Reverse(weight),
                Reverse(r.get(3)?),
                r.get(4)?,
            ))
        })?;
        for id in dirty.iter() {
            if let Some(old) = self.by_id.remove(id) {
                self.active.remove(&old);
                self.waiting.remove(&old);
            }
        }
        for row in rows {
            let rank = row?;
            self.by_id.insert(rank.4.clone(), rank.clone());
            self.active.insert(rank);
        }
        while self.active.len() > cap {
            if let Some(last) = self.active.pop_last() {
                if since.is_some() {
                    dirty.push(last.4.clone());
                }
                self.waiting.insert(last);
            }
        }
        while self.active.len() < cap
            || matches!((self.active.last(),self.waiting.first()),(Some(a),Some(w)) if w<a)
        {
            let Some(next) = self.waiting.pop_first() else {
                break;
            };
            if self.active.len() == cap {
                if let Some(last) = self.active.pop_last() {
                    dirty.push(last.4.clone());
                    self.waiting.insert(last);
                }
            }
            dirty.push(next.4.clone());
            self.active.insert(next);
        }
        dirty.sort_unstable();
        dirty.dedup();
        Ok(dirty
            .iter()
            .filter(|id| self.by_id.get(*id).is_some_and(|r| self.active.contains(r)))
            .cloned()
            .collect())
    }
}
