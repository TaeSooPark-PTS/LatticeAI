use std::collections::{BTreeSet, HashMap};

use super::*;
use crate::temporal::read_temporal_interval;
use crate::temporal_state::node_temporal_states;
use crate::viewer_scope::{foreign_conversation_ids, normalize_viewer};
use lattice_base::pytext::{parse_iso, safe_loads, truncate_chars};

pub const MAX_EVIDENCE: usize = 24;
const EXCERPT_CHARS: usize = 2_000;

/// A piece of knowledge that a decision rests on, with the words that matter if any.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceAsk {
    pub node_id: String,
    #[serde(default)]
    pub quote: String,
}

/// Evidence as it was when the decision was made. Later edits do not reach it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidencePin {
    pub node_id: String,
    pub node_type: String,
    pub title: String,
    pub excerpt: String,
    #[serde(default)]
    pub quote: String,
    /// Hash of the whole text, which names the revision.
    pub content_hash: String,
    /// When the fact holds in the world.
    pub valid_from: Option<String>,
    pub valid_until: Option<String>,
    /// When the app learned it.
    pub recorded_at: String,
    /// When the decision looked at it.
    pub pinned_at: String,
    pub graph_revision: String,
    /// Whether it was already replaced by something newer at that time.
    pub outdated: bool,
    /// Whether the reader has no right to see the evidence. Its words are left out then.
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceState {
    Same,
    Changed,
    Superseded,
    Missing,
}

pub(crate) struct Content {
    node_type: String,
    title: String,
    text: String,
    metadata: Map<String, Value>,
    created_at: String,
    superseded_by: Option<String>,
}

/// What a node says now: its passages, or its summary when it has none.
pub(crate) fn content_of(conn: &Connection, node_id: &str) -> Result<Option<Content>, CoreError> {
    let node = conn
        .query_row(
            "SELECT n.type, n.title, COALESCE(n.summary, ''), n.metadata_json, n.created_at,
                    v.superseded_by
             FROM nodes n LEFT JOIN nodes_v2 v ON v.id = n.id WHERE n.id = ?1",
            [node_id],
            |row| {
                Ok(Content {
                    node_type: row.get(0)?,
                    title: row.get(1)?,
                    text: row.get(2)?,
                    metadata: safe_loads(row.get::<_, Option<String>>(3)?.as_deref()),
                    created_at: row.get(4)?,
                    superseded_by: row.get(5)?,
                })
            },
        )
        .optional()?;
    let Some(mut node) = node else {
        return Ok(None);
    };
    let mut statement =
        conn.prepare_cached("SELECT text FROM chunks WHERE source_node = ?1 ORDER BY rowid")?;
    let chunks = statement
        .query_map([node_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    if !chunks.is_empty() {
        node.text = chunks.join("\n");
    }
    Ok(Some(node))
}

impl Content {
    pub(crate) fn into_words(self) -> (String, String) {
        (self.title, self.text)
    }

    pub(crate) fn hash(&self) -> Result<String, CoreError> {
        hash_of(&[&self.title, &self.text])
    }
}

fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn pin(
    conn: &Connection,
    asker: Asker<'_>,
    asks: &[EvidenceAsk],
    now: &str,
) -> Result<Vec<EvidencePin>, CoreError> {
    if asks.len() > MAX_EVIDENCE {
        return Err(refused("too_many_evidence"));
    }
    let ids: Vec<String> = asks.iter().map(|ask| ask.node_id.trim().into()).collect();
    if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
        return Err(refused("evidence_twice"));
    }
    let viewer = normalize_viewer(asker.person).unwrap_or_default();
    let hidden = foreign_conversation_ids(conn, &ids, &viewer)?;
    let states = node_temporal_states(conn, &ids, parse_iso(Some(now)).unwrap_or(f64::MAX))?;
    let revision = crate::graph_write::graph_revision(conn).to_string();
    ids.into_iter()
        .zip(asks)
        .map(|(node_id, ask)| {
            let missing = || refused("evidence_missing");
            let workspace = node_effective_workspace(conn, &node_id)?;
            if workspace.as_deref() != Some(asker.workspace) || hidden.contains(&node_id) {
                return Err(missing());
            }
            let content = content_of(conn, &node_id)?.ok_or_else(missing)?;
            let quote = ask.quote.trim();
            if !quote.is_empty() && !squeezed(&content.text).contains(&squeezed(quote)) {
                return Err(refused("quote_missing"));
            }
            let times = read_temporal_interval(
                &Value::Object(content.metadata.clone()),
                &content.created_at,
                content.superseded_by.as_deref(),
            );
            Ok(EvidencePin {
                content_hash: content.hash()?,
                excerpt: truncate_chars(&content.text, EXCERPT_CHARS),
                quote: truncate_chars(quote, EXCERPT_CHARS),
                node_type: content.node_type,
                title: content.title,
                valid_from: times.valid_from,
                valid_until: times.valid_until,
                recorded_at: times.recorded_at,
                pinned_at: now.into(),
                graph_revision: revision.clone(),
                outdated: states.get(&node_id).is_some_and(|s| s.is_superseded()),
                node_id,
                hidden: false,
            })
        })
        .collect()
}

/// Leaves out the words of evidence that a colleague of the owner may not read, or no longer.
pub(super) fn redact(
    conn: &Connection,
    asker: Asker<'_>,
    pins: &mut [EvidencePin],
) -> Result<(), CoreError> {
    let ids: Vec<String> = pins.iter().map(|pin| pin.node_id.clone()).collect();
    let viewer = normalize_viewer(asker.person).unwrap_or_default();
    let foreign = foreign_conversation_ids(conn, &ids, &viewer)?;
    for pin in pins {
        let workspace = node_effective_workspace(conn, &pin.node_id)?;
        if workspace.as_deref() == Some(asker.workspace) && !foreign.contains(&pin.node_id) {
            continue;
        }
        pin.hidden = true;
        for text in [&mut pin.title, &mut pin.excerpt, &mut pin.quote] {
            text.clear();
        }
    }
    Ok(())
}

/// How the evidence of decisions looks today, by node and pinned hash.
pub fn evidence_states(
    conn: &Connection,
    pins: &[EvidencePin],
    now: f64,
) -> Result<Vec<EvidenceState>, CoreError> {
    let ids: Vec<String> = pins.iter().map(|pin| pin.node_id.clone()).collect();
    let states = node_temporal_states(conn, &ids, now)?;
    let mut hashes: HashMap<&str, Option<String>> = HashMap::new();
    for id in &ids {
        let hash = content_of(conn, id)?
            .map(|found| found.hash())
            .transpose()?;
        hashes.insert(id, hash);
    }
    Ok(pins
        .iter()
        .map(|pin| match hashes.get(pin.node_id.as_str()) {
            Some(Some(hash)) => {
                let superseded = states.get(&pin.node_id).is_some_and(|s| s.is_superseded());
                if superseded && !pin.outdated {
                    EvidenceState::Superseded
                } else if *hash != pin.content_hash {
                    EvidenceState::Changed
                } else {
                    EvidenceState::Same
                }
            }
            _ => EvidenceState::Missing,
        })
        .collect())
}
