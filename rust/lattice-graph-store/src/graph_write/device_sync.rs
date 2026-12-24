//! The part of one workspace that paired devices share, as documents.
//!
//! A node with its text, or a relation, is one document. Its bytes are the same on every device
//! that has the same knowledge: owners, workspaces and places on a disk are left out and stay as
//! they are on each device. Knowledge that is private or marked to stay here is never exported.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::{json, Map, Value};

use lattice_base::pytext::safe_loads;
use lattice_base::store::CoreError;
use lattice_store_api::graph::{EdgeSpec, NodeSpec};

use super::chunk_parents::{chunk_parents_exist, import_chunk_parents, purge_stale_chunks};
use super::documents::delete_node_subgraph;
use super::pyaux::json_of;
use super::share_import::{is_shareable_node, LOCAL_ONLY_FLAGS};
use super::taxonomy::edge_type_from_legacy;
use super::GraphWriter;
use crate::read::DEFAULT_WORKSPACE_ID;

/// Keys that mean something only on the device that wrote them.
const OWN_KEYS: &[&str] = &[
    "absolute_path",
    "blob_path",
    "conversation_id",
    "file_path",
    "local_path",
    "owner",
    "owner_id",
    "path",
    "permissions",
    "root_path",
    "source_file",
    "source_path",
    "uploader",
    "user_email",
    "user_id",
    "visibility",
    "workspace_id",
];
/// Where a document lies on this computer. It is noted again on each device.
const PLACE: &str = "Source";
const NODE: &str = "node:";
const EDGE: &str = "edge:";
const SEPARATOR: char = '\u{1f}';
/// Text of one document above this size stays on its device.
pub const LARGEST_DOCUMENT: usize = 16 * 1024 * 1024;

/// Which knowledge of a workspace is offered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedPart {
    pub workspace: String,
    /// Only these nodes and what was read out of them. Nothing means every node.
    pub only: Option<BTreeSet<String>>,
    /// Only what changed at this time or later.
    pub since: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedDocument {
    pub name: String,
    pub stamp: String,
    pub value: Vec<u8>,
}

/// A document as it should be. No bytes mean that it should not exist.
#[derive(Debug, Clone, Copy)]
pub struct SharedTarget<'a> {
    pub name: &'a str,
    pub expected: Option<[u8; 32]>,
    pub stamp: &'a str,
    pub value: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SharedOutcome {
    Done,
    /// The document is not what was expected, so it was left alone.
    Changed,
    Blocked(&'static str),
}

/// Whose workspace takes the documents of another device.
#[derive(Debug, Clone, Copy)]
pub struct SharedInto<'a> {
    pub workspace: &'a str,
    pub owner: Option<&'a str>,
}

/// What is known about a node before its text is read.
struct Found {
    kind: String,
    title: String,
    summary: Option<String>,
    metadata: Map<String, Value>,
    raw: Map<String, Value>,
    updated_at: String,
    workspace: Option<String>,
    visibility: Option<String>,
    superseded_by: Option<String>,
    valid_from: Option<String>,
    valid_to: Option<String>,
}

const FOUND: &str = "SELECT n.id, n.type, n.title, n.summary, n.metadata_json, n.raw_json, \
     n.updated_at, v.workspace_id, v.visibility, v.superseded_by, v.valid_from, v.valid_to \
     FROM nodes n LEFT JOIN nodes_v2 v ON v.id = n.id";

impl Found {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, Self)> {
        let json = |index| -> rusqlite::Result<Map<String, Value>> {
            Ok(safe_loads(row.get::<_, Option<String>>(index)?.as_deref()))
        };
        Ok((
            row.get(0)?,
            Self {
                kind: row.get(1)?,
                title: row.get(2)?,
                summary: row.get(3)?,
                metadata: json(4)?,
                raw: json(5)?,
                updated_at: row.get(6)?,
                workspace: row.get(7)?,
                visibility: row.get(8)?,
                superseded_by: row.get(9)?,
                valid_from: row.get(10)?,
                valid_to: row.get(11)?,
            },
        ))
    }

    fn home(&self) -> &str {
        self.workspace
            .as_deref()
            .filter(|id| !id.is_empty())
            .or_else(|| self.metadata.get("workspace_id").and_then(Value::as_str))
            .unwrap_or(DEFAULT_WORKSPACE_ID)
    }

    fn is_in(&self, workspace: &str) -> bool {
        self.home() == workspace
    }

    fn may_leave(&self) -> bool {
        let private = |value: Option<&str>| value == Some("private");
        self.kind != PLACE
            && is_shareable_node(&self.kind, &self.metadata)
            && !private(self.visibility.as_deref())
            && !private(self.metadata.get("visibility").and_then(Value::as_str))
            && !flagged(&self.raw)
    }

    /// Whether the node was read out of something and has no owner of its own.
    fn is_extracted(&self) -> bool {
        self.metadata.get("auto_extracted").and_then(Value::as_bool) == Some(true)
    }

    fn source(&self) -> Option<&str> {
        self.metadata.get("source_node").and_then(Value::as_str)
    }
}

fn flagged(fields: &Map<String, Value>) -> bool {
    let set = |flag: &&str| fields.get(*flag).and_then(Value::as_bool) == Some(true);
    LOCAL_ONLY_FLAGS.iter().any(set)
}

/// The same bytes for the same content, whatever order the keys were written in.
fn canonical(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<_> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            let entries = entries.into_iter();
            Value::Object(
                entries
                    .map(|(key, value)| (key, canonical(value)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonical).collect()),
        other => other,
    }
}

fn is_own(key: &str, value: &Value) -> bool {
    OWN_KEYS.contains(&key)
        || (key == "source_uri"
            && !value
                .as_str()
                .is_some_and(|uri| uri.starts_with("https://") || uri.starts_with("http://")))
}

fn portable(fields: &Map<String, Value>) -> Map<String, Value> {
    fields
        .iter()
        .filter(|(key, value)| !is_own(key, value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// The fields of another device with those that only this device knows.
fn localized(
    incoming: Map<String, Value>,
    here: Option<&Map<String, Value>>,
    into: SharedInto<'_>,
) -> Map<String, Value> {
    let mut fields = portable(&incoming);
    let own = here.into_iter().flatten().filter(|(k, v)| is_own(k, v));
    fields.extend(own.map(|(key, value)| (key.clone(), value.clone())));
    if here.is_none() {
        fields.insert("workspace_id".into(), json!(into.workspace));
        if let Some(owner) = into.owner {
            fields.insert("owner".into(), json!(owner));
        }
    }
    fields
}

fn rows<T>(
    conn: &Connection,
    sql: &str,
    id: &str,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, CoreError> {
    let mut statement = conn.prepare_cached(sql)?;
    let rows = statement.query_map([id], read)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn node_value(conn: &Connection, id: &str, node: &Found) -> Result<Vec<u8>, CoreError> {
    let chunks = rows(
        conn,
        "SELECT id, text, metadata_json FROM chunks WHERE source_node = ?1 ORDER BY id",
        id,
        |row| {
            let metadata = safe_loads(row.get::<_, Option<String>>(2)?.as_deref());
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "text": row.get::<_, String>(1)?,
                "metadata": portable(&metadata),
            }))
        },
    )?;
    let parents = if chunk_parents_exist(conn) {
        rows(
            conn,
            "SELECT id, parent_index, text, metadata_json FROM chunk_parents \
             WHERE source_node = ?1 ORDER BY id",
            id,
            |row| {
                let metadata = safe_loads(row.get::<_, Option<String>>(3)?.as_deref());
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "index": row.get::<_, i64>(1)?,
                    "text": row.get::<_, String>(2)?,
                    "metadata": portable(&metadata),
                }))
            },
        )?
    } else {
        Vec::new()
    };
    bytes(json!({
        "type": node.kind,
        "title": node.title,
        "summary": node.summary,
        "metadata": portable(&node.metadata),
        "raw": portable(&node.raw),
        "superseded_by": node.superseded_by,
        "valid_from": node.valid_from,
        "valid_to": node.valid_to,
        "chunks": chunks,
        "parents": parents,
    }))
}

fn bytes(value: Value) -> Result<Vec<u8>, CoreError> {
    serde_json::to_vec(&canonical(value)).map_err(|err| CoreError::Runtime(err.to_string()))
}

fn find(conn: &Connection, id: &str) -> Result<Option<Found>, CoreError> {
    Ok(conn
        .prepare_cached(&format!("{FOUND} WHERE n.id = ?1"))?
        .query_row([id], Found::read)
        .optional()?
        .map(|(_, found)| found))
}

fn edge_name(kind: &str, from: &str, to: &str) -> String {
    format!("{EDGE}{kind}{SEPARATOR}{from}{SEPARATOR}{to}")
}

fn edge_ends(name: &str) -> Option<(&str, &str, &str)> {
    let mut parts = name.strip_prefix(EDGE)?.split(SEPARATOR);
    let ends = (parts.next()?, parts.next()?, parts.next()?);
    parts.next().is_none().then_some(ends)
}

fn edge_value(weight: f64, metadata: &Map<String, Value>) -> Result<Vec<u8>, CoreError> {
    bytes(json!({"weight": weight, "metadata": portable(metadata)}))
}

/// Whether everything that a node was read out of has to stay here, so that the node must too.
fn is_only_of_held(conn: &Connection, id: &str, node: &Found) -> Result<bool, CoreError> {
    let may_leave = |id: &str| -> Result<Option<bool>, CoreError> {
        Ok(find(conn, id)?
            .filter(|node| node.kind != PLACE && !node.is_extracted())
            .map(|node| node.may_leave()))
    };
    if let Some(source) = node.source() {
        return Ok(may_leave(source)? == Some(false));
    }
    if !node.is_extracted() {
        return Ok(false);
    }
    let origins = rows(
        conn,
        "SELECT from_node FROM edges WHERE to_node = ?1",
        id,
        |row| row.get::<_, String>(0),
    )?;
    let mut held = false;
    for origin in origins {
        match may_leave(&origin)? {
            Some(true) => return Ok(false),
            Some(false) => held = true,
            None => {}
        }
    }
    Ok(held)
}

/// Hands over every document of a workspace that may be shared, the nodes first.
pub fn scan_shared(
    conn: &Connection,
    part: &SharedPart,
    each: &mut dyn FnMut(SharedDocument) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    let mut admitted: HashSet<String> = HashSet::new();
    let mut statement = conn.prepare(&format!("{FOUND} ORDER BY n.id"))?;
    let mut found = statement.query([])?;
    let mut held: HashSet<String> = HashSet::new();
    while let Some(row) = found.next()? {
        let (id, node) = Found::read(row)?;
        if !node.is_in(&part.workspace) {
            continue;
        }
        if !node.may_leave() {
            continue;
        }
        let chosen = part.only.as_ref().is_none_or(|only| {
            only.contains(&id) || node.source().is_some_and(|source| only.contains(source))
        });
        // WHY: a document cannot be written elsewhere without all of its pieces.
        let recent = match &part.since {
            Some(since) if node.updated_at < *since => match node.source() {
                Some(source) => find(conn, source)?.is_some_and(|of| of.updated_at >= *since),
                None => false,
            },
            _ => true,
        };
        if chosen && recent {
            admitted.insert(id);
        }
    }
    for id in &admitted {
        let Some(node) = find(conn, id)? else {
            continue;
        };
        if is_only_of_held(conn, id, &node)? {
            held.insert(id.clone());
            continue;
        }
        let value = node_value(conn, id, &node)?;
        if value.len() <= LARGEST_DOCUMENT {
            each(SharedDocument {
                name: format!("{NODE}{id}"),
                stamp: node.updated_at,
                value,
            })?;
        }
    }
    let mut statement = conn
        .prepare("SELECT from_node, to_node, type, weight, metadata_json, created_at FROM edges")?;
    let mut edges = statement.query([])?;
    while let Some(row) = edges.next()? {
        let (from, to, kind): (String, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let shared = |id: &String| admitted.contains(id) && !held.contains(id);
        if !shared(&from) || !shared(&to) || edge_type_from_legacy(&kind) != kind {
            continue;
        }
        let metadata = safe_loads(row.get::<_, Option<String>>(4)?.as_deref());
        if !flagged(&metadata) {
            each(SharedDocument {
                name: edge_name(&kind, &from, &to),
                stamp: row.get(5)?,
                value: edge_value(row.get(3)?, &metadata)?,
            })?;
        }
    }
    Ok(())
}

/// The workspace of a node or a chunk whose text may be shown to a device that shares it.
pub fn shareable_in(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    let source: Option<String> = conn
        .prepare_cached("SELECT source_node FROM chunks WHERE id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    for id in source.iter().map(String::as_str).chain([id]) {
        let Some(node) = find(conn, id)? else {
            continue;
        };
        if !node.may_leave() || is_only_of_held(conn, id, &node)? {
            return Ok(None);
        }
        return Ok(Some(node.home().to_owned()));
    }
    Ok(None)
}

/// Whether a document that is not offered any more is still here and may be shared.
pub fn is_kept(conn: &Connection, workspace: &str, name: &str) -> Result<bool, CoreError> {
    let node_kept = |id: &str| -> Result<bool, CoreError> {
        let Some(node) = find(conn, id)? else {
            return Ok(false);
        };
        Ok(node.is_in(workspace) && node.may_leave() && !is_only_of_held(conn, id, &node)?)
    };
    if let Some(id) = name.strip_prefix(NODE) {
        return node_kept(id);
    }
    let Some((kind, from, to)) = edge_ends(name) else {
        return Ok(false);
    };
    Ok(read_edge(conn, kind, from, to)?.is_some() && node_kept(from)? && node_kept(to)?)
}

/// The weight and the fields of a relation.
type Relation = (f64, Map<String, Value>);

fn read_edge(
    conn: &Connection,
    kind: &str,
    from: &str,
    to: &str,
) -> Result<Option<Relation>, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT weight, metadata_json FROM edges \
             WHERE from_node = ?1 AND to_node = ?2 AND type = ?3",
        )?
        .query_row(params![from, to, kind], |row| {
            let metadata: Option<String> = row.get(1)?;
            Ok((row.get(0)?, safe_loads(metadata.as_deref())))
        })
        .optional()?)
}

fn field(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn object(value: &Value, key: &str) -> Map<String, Value> {
    value[key].as_object().cloned().unwrap_or_default()
}

/// Whether a piece of a document has no node yet. Its place in the index hangs on that node.
fn lacks_piece(conn: &Connection, value: &Value) -> Result<bool, CoreError> {
    let mut known = conn.prepare_cached("SELECT 1 FROM nodes WHERE id = ?1")?;
    for chunk in value["chunks"].as_array().into_iter().flatten() {
        let is_indexed = field(chunk, "text").trim().chars().count() > 1;
        if is_indexed && !known.exists([field(chunk, "id")])? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a piece is already part of another document here, which only its own change may touch.
fn takes_piece_of_another(conn: &Connection, id: &str, value: &Value) -> Result<bool, CoreError> {
    let mut places = vec![(
        "chunks",
        "SELECT 1 FROM chunks WHERE id = ?1 AND source_node <> ?2",
    )];
    if chunk_parents_exist(conn) {
        let parents = "SELECT 1 FROM chunk_parents WHERE id = ?1 AND source_node <> ?2";
        places.push(("parents", parents));
    }
    for (key, sql) in places {
        let mut others = conn.prepare_cached(sql)?;
        for piece in value[key].as_array().into_iter().flatten() {
            if others.exists([field(piece, "id").as_str(), id])? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// What the state here means for a change that expected another one.
fn compare(
    target: &SharedTarget<'_>,
    here: Option<&[u8]>,
    digest: &dyn Fn(&str, &[u8]) -> [u8; 32],
) -> Option<SharedOutcome> {
    if here.unwrap_or_default() == target.value {
        return Some(SharedOutcome::Done);
    }
    let found = here.map(|value| digest(target.name, value));
    (found != target.expected).then_some(SharedOutcome::Changed)
}

impl GraphWriter {
    /// Brings documents to the state another device gave them, in one transaction. `digest` tells
    /// how the contents that a target expects are named.
    pub fn apply_shared(
        &self,
        into: SharedInto<'_>,
        targets: &[SharedTarget<'_>],
        digest: &dyn Fn(&str, &[u8]) -> [u8; 32],
    ) -> Result<Vec<SharedOutcome>, CoreError> {
        self.write_txn(|txn| {
            targets
                .iter()
                .map(|target| match target.name.strip_prefix(NODE) {
                    Some(id) => self.apply_node(txn, into, id, target, digest),
                    None => self.apply_edge(txn, into, target, digest),
                })
                .collect()
        })
    }

    fn apply_node(
        &self,
        txn: &Transaction<'_>,
        into: SharedInto<'_>,
        id: &str,
        target: &SharedTarget<'_>,
        digest: &dyn Fn(&str, &[u8]) -> [u8; 32],
    ) -> Result<SharedOutcome, CoreError> {
        let here = find(txn, id)?;
        if let Some(node) = &here {
            if !node.is_in(into.workspace) {
                return Ok(SharedOutcome::Blocked("in another workspace"));
            }
            if !node.may_leave() {
                return Ok(SharedOutcome::Blocked("kept on this device only"));
            }
        }
        let value = here.as_ref().map(|node| node_value(txn, id, node));
        if let Some(outcome) = compare(target, value.transpose()?.as_deref(), digest) {
            return Ok(outcome);
        }
        if target.value.is_empty() {
            delete_node_subgraph(txn, id, true)?;
            return Ok(SharedOutcome::Done);
        }
        let Ok(value) = serde_json::from_slice::<Value>(target.value) else {
            return Ok(SharedOutcome::Blocked("not readable"));
        };
        let kind = field(&value, "type");
        if !is_shareable_node(&kind, &object(&value, "metadata")) {
            return Ok(SharedOutcome::Blocked("not a kind that devices share"));
        }
        if takes_piece_of_another(txn, id, &value)? {
            return Ok(SharedOutcome::Blocked(
                "a piece belongs to another document",
            ));
        }
        if lacks_piece(txn, &value)? {
            return Ok(SharedOutcome::Blocked("a piece of it is missing"));
        }
        let metadata = localized(
            object(&value, "metadata"),
            here.as_ref().map(|node| &node.metadata),
            into,
        );
        let raw = localized(
            object(&value, "raw"),
            Some(here.as_ref().map_or(&Map::new(), |node| &node.raw)),
            into,
        );
        self.upsert_node(
            txn,
            &NodeSpec {
                id: id.to_owned(),
                node_type: kind.clone(),
                title: field(&value, "title"),
                summary: field(&value, "summary"),
                metadata: metadata.clone(),
                raw: raw.clone(),
                owner: match &here {
                    Some(node) => node
                        .metadata
                        .get("owner")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    None => into.owner.map(str::to_owned),
                },
                workspace_id: Some(into.workspace.to_owned()),
                visibility: None,
            },
        )?;
        txn.execute(
            "UPDATE nodes SET type = ?2, title = ?3, summary = ?4, metadata_json = ?5, \
             raw_json = ?6, updated_at = ?7 WHERE id = ?1",
            params![
                id,
                kind,
                field(&value, "title"),
                value["summary"].as_str(),
                json_of(&metadata),
                json_of(&raw),
                target.stamp
            ],
        )?;
        txn.execute(
            "UPDATE nodes_v2 SET superseded_by = ?2, valid_from = ?3, valid_to = ?4, \
             updated_at = ?5 WHERE id = ?1",
            params![
                id,
                value["superseded_by"].as_str(),
                value["valid_from"].as_str(),
                value["valid_to"].as_str(),
                target.stamp
            ],
        )?;
        self.apply_text(txn, into, id, &value, target.stamp)?;
        Ok(SharedOutcome::Done)
    }

    /// Replaces the text of a document piece by piece, so that pieces that stay keep their vectors.
    fn apply_text(
        &self,
        txn: &Transaction<'_>,
        into: SharedInto<'_>,
        id: &str,
        value: &Value,
        stamp: &str,
    ) -> Result<(), CoreError> {
        let list = |key: &str| value[key].as_array().cloned().unwrap_or_default();
        let (chunks, parents) = (list("chunks"), list("parents"));
        let ids = |items: &[Value]| {
            items
                .iter()
                .map(|item| field(item, "id"))
                .collect::<Vec<_>>()
        };
        purge_stale_chunks(txn, id, &ids(&chunks), &ids(&parents))?;
        let parents: Vec<Value> = parents
            .iter()
            .map(|parent| {
                json!({
                    "id": parent["id"],
                    "source_node": id,
                    "parent_index": parent["index"],
                    "text": parent["text"],
                    "metadata_json": json_of(&object(parent, "metadata")),
                    "created_at": stamp,
                })
            })
            .collect();
        import_chunk_parents(txn, &parents)?;
        for chunk in &chunks {
            let mut metadata = object(chunk, "metadata");
            metadata.insert("workspace_id".into(), json!(into.workspace));
            self.upsert_chunk(
                txn,
                &field(chunk, "id"),
                id,
                &field(chunk, "text"),
                &metadata,
            )?;
        }
        Ok(())
    }

    fn apply_edge(
        &self,
        txn: &Transaction<'_>,
        into: SharedInto<'_>,
        target: &SharedTarget<'_>,
        digest: &dyn Fn(&str, &[u8]) -> [u8; 32],
    ) -> Result<SharedOutcome, CoreError> {
        let Some((kind, from, to)) = edge_ends(target.name) else {
            return Ok(SharedOutcome::Blocked("not a document that devices share"));
        };
        let here = read_edge(txn, kind, from, to)?;
        let value = here
            .as_ref()
            .map(|(weight, metadata)| edge_value(*weight, metadata));
        if let Some(outcome) = compare(target, value.transpose()?.as_deref(), digest) {
            return Ok(outcome);
        }
        for id in [from, to] {
            match find(txn, id)? {
                Some(node) if node.is_in(into.workspace) && node.may_leave() => {}
                Some(_) => return Ok(SharedOutcome::Blocked("one end is not shared here")),
                None if target.value.is_empty() => {}
                None => return Ok(SharedOutcome::Blocked("one end is missing")),
            }
        }
        if target.value.is_empty() {
            txn.execute(
                "DELETE FROM edges WHERE from_node = ?1 AND to_node = ?2 AND type = ?3",
                params![from, to, kind],
            )?;
            txn.execute(
                "DELETE FROM edges_v2 WHERE source = ?1 AND target = ?2 AND type = ?3",
                params![from, to, kind],
            )?;
            return Ok(SharedOutcome::Done);
        }
        let Ok(value) = serde_json::from_slice::<Value>(target.value) else {
            return Ok(SharedOutcome::Blocked("not readable"));
        };
        if edge_type_from_legacy(kind) != kind {
            return Ok(SharedOutcome::Blocked("not a relation that devices share"));
        }
        let weight = value["weight"].as_f64().unwrap_or(1.0);
        let metadata = localized(
            object(&value, "metadata"),
            Some(here.as_ref().map_or(&Map::new(), |(_, fields)| fields)),
            into,
        );
        self.upsert_edge(
            txn,
            &EdgeSpec {
                from_node: from.to_owned(),
                to_node: to.to_owned(),
                edge_type: kind.to_owned(),
                weight,
                legacy_label: metadata
                    .get("legacy_label")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                metadata: metadata.clone(),
            },
        )?;
        txn.execute(
            "UPDATE edges SET weight = ?1, metadata_json = ?2 \
             WHERE from_node = ?3 AND to_node = ?4 AND type = ?5",
            params![weight, json_of(&metadata), from, to, kind],
        )?;
        Ok(SharedOutcome::Done)
    }
}
