//! What held at a day, and what was known on a day. Reads only.
//!
//! Two times are kept apart. The valid time is when something is true in the world. The
//! transaction time is when the graph learned it. A replacement that was recorded after the day
//! asked about does not count yet, so the same question about the same two days keeps its answer.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, params_from_iter, Connection};
use serde::Serialize;
use serde_json::Value;

use crate::decision_store::Asker;
use crate::entity_resolution::ENTITY_NODE_TYPES;
use crate::temporal::{parse_temporal_iso, read_temporal_interval, recording_time};
use crate::temporal_state::node_temporal_states;
use crate::viewer_scope::{foreign_conversation_ids, normalize_viewer};
use lattice_base::store::CoreError;

/// The two times of a question, in seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AsOf {
    pub valid: f64,
    /// Whether a day was asked about. Without one, knowledge that names no start holds now.
    pub asked: bool,
    /// Only what the graph had learned by then. `None` takes everything it knows.
    pub known: Option<f64>,
}

impl AsOf {
    fn had_learned(&self, recorded: Option<f64>) -> bool {
        match (self.known, recorded) {
            (Some(known), Some(recorded)) => recorded <= known,
            _ => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fact {
    pub node_id: String,
    pub node_type: String,
    pub title: String,
    pub summary: String,
    #[serde(skip)]
    pub subject: Option<String>,
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    pub recorded_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    NotYetKnown,
    NotYetValid,
    Ended,
    Replaced,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LeftOut {
    pub fact: Fact,
    pub why: Why,
    pub replaced_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub relation: String,
}

/// Everything a person may see that held at one time, and what was left out.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub facts: BTreeMap<String, Fact>,
    pub left_out: BTreeMap<String, LeftOut>,
    pub links: Vec<Link>,
}

struct Row {
    fact: Fact,
    metadata: Value,
    created_at: String,
    v2_valid_from: Option<String>,
    v2_valid_to: Option<String>,
    v2_superseded_by: Option<String>,
}

fn filled(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.trim().is_empty())
}

fn epoch(value: Option<&String>) -> Option<f64> {
    parse_temporal_iso(value.map(String::as_str))
}

fn visible_rows(conn: &Connection, asker: Asker<'_>) -> Result<Vec<Row>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT n.id, n.type, n.title, n.summary, n.metadata_json, n.created_at,
                v.valid_from, v.valid_to, v.superseded_by
         FROM nodes n LEFT JOIN nodes_v2 v ON v.id = n.id
         WHERE COALESCE(NULLIF(TRIM(v.workspace_id), ''),
                        NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''),
                        'personal') = ?1
           AND n.type <> 'Chunk'
         ORDER BY n.id",
    )?;
    let mut rows: Vec<Row> = statement
        .query_map(params![asker.workspace], |row| {
            let raw: String = row.get(4)?;
            Ok(Row {
                fact: Fact {
                    node_id: row.get(0)?,
                    node_type: row.get(1)?,
                    title: row.get(2)?,
                    summary: row.get(3)?,
                    subject: None,
                    valid_from: None,
                    valid_until: None,
                    recorded_at: String::new(),
                },
                metadata: serde_json::from_str(&raw).unwrap_or(Value::Null),
                created_at: row.get(5)?,
                v2_valid_from: filled(row.get(6)?),
                v2_valid_to: filled(row.get(7)?),
                v2_superseded_by: filled(row.get(8)?),
            })
        })?
        .collect::<Result<_, _>>()?;
    let ids: Vec<String> = rows.iter().map(|row| row.fact.node_id.clone()).collect();
    let viewer = normalize_viewer(asker.person).unwrap_or_default();
    let hidden = foreign_conversation_ids(conn, &ids, &viewer)?;
    rows.retain(|row| !hidden.contains(&row.fact.node_id));
    Ok(rows)
}

/// `replaced -> [(successor, recorded)]` from both edge tables.
fn replacements(conn: &Connection) -> Result<HashMap<String, Vec<(String, String)>>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT to_node, from_node, created_at FROM edges WHERE type = 'SUPERSEDES'
         UNION
         SELECT target, source, created_at FROM edges_v2
         WHERE type = 'SUPERSEDES' AND COALESCE(valid_to, '') = ''
         ORDER BY 1, 2, 3",
    )?;
    let mut found: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for row in statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))? {
        let (old, new, recorded): (String, String, String) = row?;
        if old != new {
            found.entry(old).or_default().push((new, recorded));
        }
    }
    Ok(found)
}

/// When a state such as "deprecated" was recorded, from the history of the node.
fn retired_at(metadata: &Value) -> Option<f64> {
    let history = metadata.pointer("/lifecycle/history")?.as_array()?;
    let entry = history.iter().rev().find(|entry| {
        matches!(
            entry["state"].as_str(),
            Some("deprecated") | Some("superseded")
        )
    })?;
    parse_temporal_iso(entry["timestamp"].as_str())
}

/// Reads what held at `at` in the workspace of the asker. Parts of a document are not facts of
/// their own; [`passages`] finds words in them.
pub fn snapshot(conn: &Connection, asker: Asker<'_>, at: AsOf) -> Result<Snapshot, CoreError> {
    let rows = visible_rows(conn, asker)?;
    let ids: Vec<String> = rows.iter().map(|row| row.fact.node_id.clone()).collect();
    let states = node_temporal_states(conn, &ids, at.valid)?;
    let replaced = replacements(conn)?;
    let starts: HashMap<&str, Option<f64>> = rows
        .iter()
        .map(|row| {
            let interval = read_temporal_interval(&row.metadata, &row.created_at, None);
            let start =
                epoch(row.v2_valid_from.as_ref()).or_else(|| epoch(interval.valid_from.as_ref()));
            (row.fact.node_id.as_str(), start)
        })
        .collect();

    let mut found = Snapshot::default();
    for row in &rows {
        let id = &row.fact.node_id;
        let interval = read_temporal_interval(
            &row.metadata,
            &row.created_at,
            row.v2_superseded_by.as_deref(),
        );
        let recorded = recording_time(&row.metadata, &row.created_at);
        let closed_at = epoch(interval.superseded_at.as_ref());
        let closure_known = closed_at.is_none() || at.had_learned(closed_at);

        let explicit_from = row
            .metadata
            .pointer("/temporal/valid_from")
            .or_else(|| row.metadata.get("valid_from"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| row.v2_valid_from.clone())
            .filter(|text| !text.trim().is_empty());
        let own_end = if closure_known {
            interval.valid_until.clone().or(row.v2_valid_to.clone())
        } else {
            row.v2_valid_to
                .clone()
                .filter(|end| interval.valid_until.as_ref() != Some(end))
        };
        let mut end = epoch(own_end.as_ref());

        let mut successors: Vec<(String, Option<f64>)> = replaced
            .get(id)
            .into_iter()
            .flatten()
            .map(|(new, recorded)| (new.clone(), parse_temporal_iso(Some(recorded))))
            .collect();
        if let Some(new) = &interval.superseded_by {
            if !successors.iter().any(|(known, _)| known == new) {
                successors.push((new.clone(), closed_at.or_else(|| retired_at(&row.metadata))));
            }
        }
        let mut replaced_by = None;
        for (new, recorded) in successors {
            if !at.had_learned(recorded) {
                continue;
            }
            let from = starts
                .get(new.as_str())
                .copied()
                .flatten()
                .or(recorded)
                .unwrap_or(f64::NEG_INFINITY);
            if end.is_none_or(|end| from <= end) {
                end = Some(from);
                replaced_by = Some(new);
            }
        }
        let retired = states
            .get(id)
            .is_some_and(|state| state.superseded_via == Some("lifecycle"));
        if retired && at.had_learned(retired_at(&row.metadata)) {
            let from = retired_at(&row.metadata).unwrap_or(f64::NEG_INFINITY);
            end = Some(end.map_or(from, |end| end.min(from)));
        }

        let start = match &explicit_from {
            Some(from) => parse_temporal_iso(Some(from)),
            None if !at.asked || ENTITY_NODE_TYPES.contains(&row.fact.node_type.as_str()) => None,
            None => parse_temporal_iso(Some(&row.created_at)),
        };
        let why = if !at.had_learned(recorded) {
            Some(Why::NotYetKnown)
        } else if end.is_some_and(|end| end <= at.valid) {
            Some(if replaced_by.is_some() {
                Why::Replaced
            } else {
                Why::Ended
            })
        } else if start.is_some_and(|start| start > at.valid) {
            Some(Why::NotYetValid)
        } else {
            None
        };
        let fact = Fact {
            subject: row
                .metadata
                .get("subject")
                .and_then(Value::as_str)
                .map(str::to_string),
            valid_from: explicit_from,
            valid_until: own_end,
            recorded_at: interval.recorded_at,
            ..row.fact.clone()
        };
        match why {
            Some(why) => {
                let left = LeftOut {
                    fact,
                    why,
                    replaced_by: replaced_by.filter(|_| why == Why::Replaced),
                };
                found.left_out.insert(id.clone(), left);
            }
            None => {
                found.facts.insert(id.clone(), fact);
            }
        }
    }
    found.links = links(conn, &found.facts, at)?;
    Ok(found)
}

/// The relationships between facts of the snapshot. One that names no days holds as long as both
/// of its ends do.
fn links(
    conn: &Connection,
    facts: &BTreeMap<String, Fact>,
    at: AsOf,
) -> Result<Vec<Link>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT e.from_node, e.to_node,
                CASE WHEN e.type IN ('CONTRADICTS', 'CONFLICTS_WITH') THEN e.type
                     ELSE UPPER(COALESCE(NULLIF(json_extract(e.metadata_json, '$.legacy_label'), ''), e.type))
                END,
                e.created_at,
                COALESCE(v.valid_from, json_extract(e.metadata_json, '$.valid_from')),
                COALESCE(v.valid_to, json_extract(e.metadata_json, '$.valid_to'),
                         json_extract(e.metadata_json, '$.valid_until')),
                COALESCE(v.superseded_by, '')
         FROM edges e
         LEFT JOIN edges_v2 v ON v.source = e.from_node AND v.target = e.to_node AND v.type = e.type
         WHERE e.type <> 'SUPERSEDES'",
    )?;
    let mut held = Vec::new();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let link = Link {
            from: row.get(0)?,
            to: row.get(1)?,
            relation: row.get(2)?,
        };
        if !facts.contains_key(&link.from) || !facts.contains_key(&link.to) {
            continue;
        }
        let created: String = row.get(3)?;
        let from: Option<String> = filled(row.get(4)?);
        let until: Option<String> = filled(row.get(5)?);
        let superseded: String = row.get(6)?;
        let ended = match epoch(until.as_ref()) {
            Some(until) => until <= at.valid,
            None => !superseded.trim().is_empty(),
        };
        let started = epoch(from.as_ref()).is_none_or(|from| from <= at.valid);
        if at.had_learned(parse_temporal_iso(Some(&created))) && started && !ended {
            held.push(link);
        }
    }
    held.sort();
    held.dedup();
    Ok(held)
}

/// The part of a longer document that holds most words of a question.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Passage {
    /// The words found anywhere in the document, by their place in the question.
    pub words: BTreeSet<usize>,
    pub text: String,
}

/// Finds the words of a question in the stored parts of the documents, as far as the graph had
/// learned them. Words are expected in lower case.
pub fn passages(
    conn: &Connection,
    words: &[String],
    at: AsOf,
) -> Result<HashMap<String, Passage>, CoreError> {
    let mut found: HashMap<String, (Passage, usize)> = HashMap::new();
    if words.is_empty() {
        return Ok(HashMap::new());
    }
    let any = vec!["instr(LOWER(text), ?) > 0"; words.len()].join(" OR ");
    let mut statement = conn.prepare(&format!(
        "SELECT source_node, text, created_at FROM chunks WHERE {any} ORDER BY source_node, id"
    ))?;
    let mut rows = statement.query(params_from_iter(words))?;
    while let Some(row) = rows.next()? {
        let created: String = row.get(2)?;
        if !at.had_learned(parse_temporal_iso(Some(&created))) {
            continue;
        }
        let text: String = row.get(1)?;
        let lower = text.to_lowercase();
        let here: BTreeSet<usize> = (0..words.len())
            .filter(|place| lower.contains(&words[*place]))
            .collect();
        let (passage, best) = found.entry(row.get(0)?).or_default();
        if here.len() > *best {
            *best = here.len();
            passage.text = text;
        }
        passage.words.extend(here);
    }
    Ok(found
        .into_iter()
        .map(|(id, (passage, _))| (id, passage))
        .collect())
}
