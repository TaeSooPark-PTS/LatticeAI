use std::collections::{BTreeMap, BTreeSet};

use lattice_graph_store::viewer_scope::retain_visible_to_viewer;
use lattice_graph_store::{filter_scoped_nodes, read_epoch};
use lattice_store_api::answers::AnswerSlot;
use lattice_store_api::epoch::GraphEpoch;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use super::Revoked;

const ID_KEYS: [&str; 5] = [
    "id",
    "node_id",
    "parent_node_id",
    "source_node",
    "source_node_id",
];

/// The part of a prompt that identifiers tracked without naming one belong to.
const UNNAMED: &str = "context";

/// Every graph node that influenced a prompt, whether or not the answer cites it.
#[derive(Debug, Default)]
pub struct ContextDeps {
    candidates: BTreeSet<String>,
    slots: BTreeMap<&'static str, BTreeSet<String>>,
    allowed: Option<BTreeSet<String>>,
    nodes: BTreeMap<String, Option<String>>,
    owners: BTreeMap<String, String>,
    links: BTreeMap<String, [String; 2]>,
    epoch: Option<GraphEpoch>,
}

impl ContextDeps {
    pub fn new(allowed: Option<BTreeSet<String>>) -> Self {
        Self {
            allowed,
            ..Self::default()
        }
    }

    pub fn track(&mut self, id: impl Into<String>) {
        self.track_in(UNNAMED, id.into());
    }

    fn track_in(&mut self, slot: &'static str, id: String) {
        if !id.is_empty() {
            self.slots.entry(slot).or_default().insert(id.clone());
            self.candidates.insert(id);
        }
    }

    /// Tracks every node or chunk identifier found anywhere in a retrieval result.
    pub fn track_all(&mut self, value: &Value) {
        self.track_slot(UNNAMED, value);
    }

    /// Does what [`Self::track_all`] does for the part `slot` of the prompt.
    pub fn track_slot(&mut self, slot: &'static str, value: &Value) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| self.track_slot(slot, item)),
            Value::Object(fields) => {
                for (key, field) in fields {
                    match field {
                        Value::String(id) if ID_KEYS.contains(&key.as_str()) => {
                            self.track_in(slot, id.clone());
                        }
                        nested => self.track_slot(slot, nested),
                    }
                }
            }
            _ => {}
        }
    }

    /// The parts of the prompt with the nodes each was filled from.
    ///
    /// Call it after [`Self::capture`], which finds the node of every tracked passage and both ends
    /// of every relationship. A part with any other identifier that is no node is reported as
    /// depending on everything.
    pub fn slots(&self) -> Vec<AnswerSlot> {
        self.slots
            .iter()
            .map(|(name, ids)| AnswerSlot {
                name,
                records: self.records(ids),
            })
            .collect()
    }

    fn records(&self, ids: &BTreeSet<String>) -> Option<BTreeSet<String>> {
        let mut records = BTreeSet::new();
        for id in ids {
            if let Some(ends) = self.links.get(id) {
                records.extend(ends.iter().cloned());
                continue;
            }
            let node = self.owners.get(id).unwrap_or(id);
            records.insert(self.nodes.get_key_value(node)?.0.clone());
        }
        Some(records)
    }

    pub fn is_empty(&self) -> bool {
        self.candidates.is_empty()
    }

    /// Resolves the tracked identifiers and fixes the store state later checks compare against.
    ///
    /// Fails when a tracked node is already hidden from the caller.
    pub fn capture(&mut self, conn: &Connection) -> Result<(), Revoked> {
        if self.is_empty() {
            return Ok(());
        }
        let unverifiable = |_| Revoked::Unverifiable;
        self.epoch = read_epoch(conn).map_err(|_| Revoked::Unverifiable)?;
        let mut ids = BTreeSet::new();
        for id in &self.candidates {
            let source: Option<String> = conn
                .query_row(
                    "SELECT source_node FROM chunks WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(unverifiable)?;
            if let Some(source) = source {
                self.owners.insert(id.clone(), source.clone());
                ids.insert(source);
            } else {
                ids.insert(id.clone());
            }
        }
        let ids: Vec<String> = ids.into_iter().collect();
        self.nodes = lattice_graph_store::read::workspaces_of(conn, &ids)
            .map_err(|_| Revoked::Unverifiable)?
            .into_iter()
            .collect();
        for id in &self.candidates {
            if self.owners.contains_key(id) || self.nodes.contains_key(id) {
                continue;
            }
            let ends = conn
                .query_row(
                    "SELECT source, target FROM edges_v2 WHERE id = ?1",
                    [id],
                    |row| Ok([row.get(0)?, row.get(1)?]),
                )
                .optional()
                .map_err(unverifiable)?;
            if let Some(ends) = ends {
                self.links.insert(id.clone(), ends);
            }
        }
        self.visible(conn)
    }

    /// Confirms that the caller may still see every node that shaped the prompt.
    pub fn verify(&mut self, conn: Option<&Connection>) -> Result<(), Revoked> {
        if self.nodes.is_empty() {
            return Ok(());
        }
        let conn = conn.ok_or(Revoked::Unverifiable)?;
        let epoch = read_epoch(conn).map_err(|_| Revoked::Unverifiable)?;
        if epoch.is_some() && epoch == self.epoch {
            return Ok(());
        }
        if epoch.as_ref().map(|now| now.lineage) != self.epoch.as_ref().map(|then| then.lineage) {
            return Err(Revoked::Context);
        }
        self.visible(conn)?;
        self.epoch = epoch;
        Ok(())
    }

    fn visible(&self, conn: &Connection) -> Result<(), Revoked> {
        let ids: Vec<String> = self.nodes.keys().cloned().collect();
        let current = lattice_graph_store::read::workspaces_of(conn, &ids)
            .map_err(|_| Revoked::Unverifiable)?;
        let unmoved = self
            .nodes
            .iter()
            .all(|(id, workspace)| current.get(id) == Some(workspace));
        let scoped = filter_scoped_nodes(conn, ids, self.allowed.as_ref(), true, String::clone)
            .and_then(|ids| {
                retain_visible_to_viewer(conn, ids, self.allowed.as_ref(), String::clone)
            })
            .map_err(|_| Revoked::Unverifiable)?;
        if unmoved && scoped.len() == self.nodes.len() {
            Ok(())
        } else {
            Err(Revoked::Context)
        }
    }
}
