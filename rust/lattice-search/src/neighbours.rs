//! The nodes around the word matches of a graph search.
//!
//! A search starts from many nodes whose neighbours overlap, and it shows only the best of them.
//! So it reads which nodes are near first, and the text of a node only when the node is shown.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use lattice_base::pytext::safe_loads;
use lattice_base::store::CoreError;
use lattice_graph_store::read::{column_json, filter_scoped_nodes, read_tables};
use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::service::Scope;

/// One relationship, as a search result names it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Link {
    pub id: Value,
    pub link_type: Value,
    pub weight: Value,
    pub from: String,
    pub to: String,
}

/// A node near a start node, with the first link that joins the two directly.
pub(crate) struct Neighbour {
    pub id: String,
    pub link: Option<Rc<Link>>,
}

/// Looks up neighbours for the start nodes of one search.
pub(crate) struct Neighbourhoods<'a> {
    conn: &'a Connection,
    scope: &'a Scope,
    depth: i64,
    limit: usize,
    /// When each node that was met so far changed, or `None` for one the scope may not see.
    seen: HashMap<String, Option<Option<String>>>,
}

fn holes(count: usize) -> String {
    vec!["?"; count].join(",")
}

impl<'a> Neighbourhoods<'a> {
    pub(crate) fn new(conn: &'a Connection, scope: &'a Scope, depth: i64, limit: usize) -> Self {
        Self {
            conn,
            scope,
            depth,
            limit,
            seen: HashMap::new(),
        }
    }

    /// The nodes that the walk from `start` reaches, the ones that changed last first.
    pub(crate) fn around(&mut self, start: &str) -> Result<Vec<Neighbour>, CoreError> {
        let (reached, links) = self.walk(start)?;
        self.meet(&reached)?;
        let changed = |id: &str| self.seen.get(id).and_then(Option::as_ref);
        if changed(start).is_none() {
            return Ok(Vec::new());
        }
        let mut near: Vec<(&Option<String>, &String)> = reached
            .iter()
            .filter(|id| *id != start)
            .filter_map(|id| Some((changed(id)?, id)))
            .collect();
        near.sort_by(|a, b| b.0.cmp(a.0).then_with(|| a.1.cmp(b.1)));

        let mut joined: HashMap<&str, &Rc<Link>> = HashMap::new();
        for link in &links {
            let other = match (link.from == start, link.to == start) {
                (true, _) => link.to.as_str(),
                (_, true) => link.from.as_str(),
                _ => continue,
            };
            joined.entry(other).or_insert(link);
        }
        Ok(near
            .into_iter()
            .map(|(_, id)| Neighbour {
                id: id.clone(),
                link: joined.get(id.as_str()).map(|link| Rc::clone(link)),
            })
            .collect())
    }

    fn walk(&self, start: &str) -> Result<(BTreeSet<String>, Vec<Rc<Link>>), CoreError> {
        let (_, edges_table) = read_tables(self.conn);
        let mut reached = BTreeSet::from([start.to_string()]);
        let mut frontier = reached.clone();
        let mut links: Vec<Rc<Link>> = Vec::new();
        let mut known: BTreeSet<String> = BTreeSet::new();
        for _ in 0..self.depth {
            if frontier.is_empty() || reached.len() >= self.limit {
                break;
            }
            let holes = holes(frontier.len());
            let mut statement = self.conn.prepare_cached(&format!(
                "SELECT id, from_node, to_node, type, weight FROM {edges_table} \
                 WHERE from_node IN ({holes}) OR to_node IN ({holes}) \
                 ORDER BY weight DESC, id ASC LIMIT {}",
                self.limit * 3
            ))?;
            let ends = rusqlite::params_from_iter(frontier.iter().chain(frontier.iter()));
            let rows = statement.query_map(ends, |row| {
                Ok(Link {
                    id: column_json(row, "id")?,
                    link_type: column_json(row, "type")?,
                    weight: column_json(row, "weight")?,
                    from: row.get("from_node")?,
                    to: row.get("to_node")?,
                })
            })?;
            let mut next = BTreeSet::new();
            for link in rows.filter_map(Result::ok) {
                for end in [&link.from, &link.to] {
                    if !reached.contains(end) && reached.len() < self.limit {
                        reached.insert(end.clone());
                        next.insert(end.clone());
                    }
                }
                if known.insert(link.id.to_string()) {
                    links.push(Rc::new(link));
                }
            }
            frontier = next;
        }
        Ok((reached, links))
    }

    /// Reads whether the scope sees each of `ids`, and when it changed, once for each search.
    fn meet(&mut self, ids: &BTreeSet<String>) -> Result<(), CoreError> {
        let new: Vec<&String> = ids
            .iter()
            .filter(|id| !self.seen.contains_key(*id))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let (nodes_table, _) = read_tables(self.conn);
        let mut statement = self.conn.prepare_cached(&format!(
            "SELECT id, updated_at FROM {nodes_table} WHERE id IN ({})",
            holes(new.len())
        ))?;
        let rows = statement.query_map(rusqlite::params_from_iter(new.iter()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?;
        let found: Vec<(String, Option<String>)> = rows.filter_map(Result::ok).collect();
        let visible = filter_scoped_nodes(
            self.conn,
            found,
            self.scope.allowed_workspaces.as_ref(),
            self.scope.include_legacy_global,
            |(id, _)| id.clone(),
        )?;
        for id in new {
            self.seen.insert(id.clone(), None);
        }
        for (id, changed) in visible {
            self.seen.insert(id, Some(changed));
        }
        Ok(())
    }
}

/// The fields of each node in `ids`, by id.
pub(crate) fn node_texts(
    conn: &Connection,
    ids: &[&str],
) -> Result<HashMap<String, Value>, CoreError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let (nodes_table, _) = read_tables(conn);
    let mut statement = conn.prepare_cached(&format!(
        "SELECT id, type, title, summary, metadata_json, updated_at FROM {nodes_table} \
         WHERE id IN ({})",
        holes(ids.len())
    ))?;
    let rows = statement.query_map(rusqlite::params_from_iter(ids), |row| {
        let mut node = Map::new();
        for name in ["type", "title", "summary", "updated_at"] {
            node.insert(name.into(), column_json(row, name)?);
        }
        let metadata: Option<String> = row.get("metadata_json")?;
        node.insert(
            "metadata".into(),
            Value::Object(safe_loads(metadata.as_deref())),
        );
        Ok((row.get::<_, String>("id")?, Value::Object(node)))
    })?;
    Ok(rows.filter_map(Result::ok).collect())
}
