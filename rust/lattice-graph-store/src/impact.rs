//! What would lose its footing if a piece of knowledge were wrong. Reads only.

use std::collections::{HashMap, HashSet};

use rusqlite::{params_from_iter, Connection};
use serde::{Deserialize, Serialize};

use crate::decision_store::Asker;
use crate::graph_write::taxonomy::edge_type_from_legacy;
use crate::learning_loop::node_effective_workspace;
use crate::temporal_state::node_temporal_states;
use crate::viewer_scope::{foreign_conversation_ids, normalize_viewer};
use lattice_base::store::CoreError;

pub const MAX_STEPS: u32 = 5;
pub const MAX_AFFECTED: usize = 200;
const ID_BATCH: usize = 400;

/// In these relations the first node rests on the second.
const RESTS_ON: [&str; 5] = [
    "DEPENDS_ON",
    "DERIVED_FROM",
    "EVOLVES_FROM",
    "REFERENCES",
    "USES",
];
/// In these relations the second node follows from the first.
const LEADS_TO: [&str; 3] = ["IMPLIES", "TRIGGERED", "USED_IN"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Affected {
    pub node_id: String,
    pub node_type: String,
    pub title: String,
    pub steps: u32,
    /// The node through which it is affected.
    pub through: String,
    pub relation: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Impact {
    pub assumed_false: Vec<Affected>,
    pub affected: Vec<Affected>,
    /// Whether there is more than the list holds.
    pub truncated: bool,
}

/// The nodes among `ids` that a person may see in a workspace, with their type and title.
pub fn visible_nodes(
    conn: &Connection,
    asker: Asker<'_>,
    ids: &[String],
) -> Result<HashMap<String, (String, String)>, CoreError> {
    let viewer = normalize_viewer(asker.person).unwrap_or_default();
    let hidden = foreign_conversation_ids(conn, ids, &viewer)?;
    let mut found = HashMap::new();
    for part in ids.chunks(ID_BATCH) {
        let marks = vec!["?"; part.len()].join(",");
        let mut statement = conn.prepare(&format!(
            "SELECT id, type, title FROM nodes WHERE id IN ({marks})"
        ))?;
        let rows = statement.query_map(params_from_iter(part), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, kind, title) = row?;
            let home = node_effective_workspace(conn, &id)?;
            if !hidden.contains(&id) && home.as_deref() == Some(asker.workspace) {
                found.insert(id, (kind, title));
            }
        }
    }
    Ok(found)
}

/// `(affected, through, relation)` for everything one step away from `ids`.
fn next_step(
    conn: &Connection,
    ids: &[String],
) -> Result<Vec<(String, String, String)>, CoreError> {
    let mut found = Vec::new();
    for part in ids.chunks(ID_BATCH) {
        let marks = vec!["?"; part.len()].join(",");
        for (near, far, relations) in [
            ("to_node", "from_node", &RESTS_ON[..]),
            ("from_node", "to_node", &LEADS_TO[..]),
        ] {
            let mut statement = conn.prepare(&format!(
                "SELECT {far}, {near}, type FROM edges WHERE {near} IN ({marks}) ORDER BY {far}, {near}, type"
            ))?;
            let rows = statement.query_map(params_from_iter(part), |row| {
                Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?))
            })?;
            for row in rows {
                let (affected, through, kind) = row?;
                let relation = edge_type_from_legacy(&kind);
                if relations.contains(&relation.as_str()) {
                    found.push((affected, through, relation));
                }
            }
        }
    }
    Ok(found)
}

/// Follows what rests on `wrong`, nearest first. Knowledge that is out of date is left out.
pub fn affected_by(
    conn: &Connection,
    asker: Asker<'_>,
    wrong: &[String],
    now: f64,
) -> Result<Impact, CoreError> {
    let mut impact = Impact::default();
    let roots = visible_nodes(conn, asker, wrong)?;
    for id in wrong {
        let (node_type, title) = roots
            .get(id)
            .cloned()
            .ok_or_else(|| CoreError::InvalidRequest("decision.evidence_missing".into()))?;
        impact.assumed_false.push(Affected {
            node_id: id.clone(),
            node_type,
            title,
            steps: 0,
            through: String::new(),
            relation: String::new(),
        });
    }
    let mut seen: HashSet<String> = wrong.iter().cloned().collect();
    let mut edge: Vec<String> = wrong.to_vec();
    for steps in 1..=MAX_STEPS {
        let mut reached = next_step(conn, &edge)?;
        reached.retain(|(id, _, _)| seen.insert(id.clone()));
        let ids: Vec<String> = reached.iter().map(|(id, _, _)| id.clone()).collect();
        let visible = visible_nodes(conn, asker, &ids)?;
        let states = node_temporal_states(conn, &ids, now)?;
        edge.clear();
        for (node_id, through, relation) in reached {
            let outdated = states
                .get(&node_id)
                .is_some_and(|state| state.is_superseded());
            let Some((node_type, title)) = visible.get(&node_id).filter(|_| !outdated) else {
                continue;
            };
            if impact.affected.len() == MAX_AFFECTED {
                impact.truncated = true;
                return Ok(impact);
            }
            edge.push(node_id.clone());
            impact.affected.push(Affected {
                node_id,
                node_type: node_type.clone(),
                title: title.clone(),
                steps,
                through,
                relation,
            });
        }
        if edge.is_empty() {
            return Ok(impact);
        }
    }
    impact.truncated = !next_step(conn, &edge)?
        .iter()
        .all(|(id, _, _)| seen.contains(id));
    Ok(impact)
}
