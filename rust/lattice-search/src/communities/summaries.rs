use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};

use lattice_base::store::CoreError;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::leiden::{HierarchyLevel, WeightedGraph};
use super::CommunityInput;
use crate::graph_layout::{layout_3d, CommunityGroup, Position3};
use crate::grounding::content_tokens;

const CENTRAL_TITLES: usize = 3;
const TOP_TERMS: usize = 5;
const MAX_BRIDGES: usize = 5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommunityCentroid {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommunitySummary {
    pub community_id: String,
    pub level: usize,
    pub parent_id: Option<String>,
    pub title: String,
    pub summary: String,
    pub member_count: usize,
    pub modularity_gain: f64,
    pub member_ids: Vec<String>,
    pub bridge_ids: Vec<String>,
    pub centroid: CommunityCentroid,
    pub top_terms: Vec<String>,
    pub node_types: BTreeMap<String, usize>,
}

fn community_id(workspace_id: &str, level: usize, members: &[String]) -> String {
    let mut digest = Sha256::new();
    for member in members {
        digest.update(member.as_bytes());
        digest.update(b"\n");
    }
    let hex: String = digest
        .finalize()
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{workspace_id}:L{level}:{hex}")
}

fn groups_of(assignment: &[usize]) -> Vec<Vec<usize>> {
    let count = assignment.iter().copied().max().map_or(0, |m| m + 1);
    let mut groups = vec![Vec::new(); count];
    for (node, &group) in assignment.iter().enumerate() {
        groups[group].push(node);
    }
    groups
}

fn shorten(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let cut: String = trimmed.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// The words of each node, taken from its text once however many levels ask.
struct Words<'a> {
    input: &'a CommunityInput,
    of: Vec<OnceCell<Vec<String>>>,
}

impl<'a> Words<'a> {
    fn new(input: &'a CommunityInput) -> Self {
        Self {
            input,
            of: vec![OnceCell::new(); input.nodes.len()],
        }
    }

    fn of(&self, member: usize) -> &[String] {
        self.of[member].get_or_init(|| {
            let node = &self.input.nodes[member];
            let mut tokens = content_tokens(&format!("{} {}", node.title, node.summary));
            tokens.sort();
            tokens.dedup();
            tokens.retain(|token| token.chars().count() >= 2);
            tokens
        })
    }

    fn top_terms(&self, members: &[usize]) -> Vec<String> {
        let mut frequency: BTreeMap<&str, usize> = BTreeMap::new();
        for token in members.iter().flat_map(|member| self.of(*member)) {
            *frequency.entry(token).or_insert(0) += 1;
        }
        let mut ranked: Vec<(&str, usize)> = frequency.into_iter().collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        ranked
            .into_iter()
            .take(TOP_TERMS)
            .map(|(term, _)| term.to_string())
            .collect()
    }
}

struct LevelView<'a> {
    input: &'a CommunityInput,
    graph: &'a WeightedGraph,
    assignment: &'a [usize],
}

impl LevelView<'_> {
    fn internal_degree(&self, node: usize) -> f64 {
        self.graph
            .neighbors(node)
            .iter()
            .filter(|(t, _)| *t != node && self.assignment[*t] == self.assignment[node])
            .map(|e| e.1)
            .sum()
    }

    fn external_degree(&self, node: usize) -> f64 {
        self.graph
            .neighbors(node)
            .iter()
            .filter(|(t, _)| self.assignment[*t] != self.assignment[node])
            .map(|e| e.1)
            .sum()
    }

    fn modularity_gain(&self, members: &[usize]) -> f64 {
        let m2 = self.graph.total_weight();
        if m2 <= 0.0 {
            return 0.0;
        }
        let total: f64 = members.iter().map(|m| self.graph.degree(*m)).sum();
        let inside: f64 = members
            .iter()
            .map(|m| self.internal_degree(*m))
            .sum::<f64>();
        let value = inside / m2 - (total / m2).powi(2);
        (value * 1e6).round() / 1e6
    }

    fn central(&self, members: &[usize]) -> Vec<usize> {
        let mut ranked: Vec<(f64, usize)> = members
            .iter()
            .map(|m| (self.internal_degree(*m), *m))
            .collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        ranked.into_iter().map(|(_, m)| m).collect()
    }

    fn bridges(&self, members: &[usize]) -> Vec<String> {
        let mut ranked: Vec<(f64, usize)> = members
            .iter()
            .map(|m| (self.external_degree(*m), *m))
            .filter(|(w, _)| *w > 0.0)
            .collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        ranked
            .into_iter()
            .take(MAX_BRIDGES)
            .map(|(_, m)| self.input.nodes[m].id.clone())
            .collect()
    }
}

fn describe(
    input: &CommunityInput,
    central: &[usize],
    terms: &[String],
    bridges: usize,
    size: usize,
) -> (String, String) {
    let titles: Vec<String> = central
        .iter()
        .take(CENTRAL_TITLES)
        .map(|m| shorten(&input.nodes[*m].title, 40))
        .filter(|t| !t.is_empty())
        .collect();
    let title = if titles.is_empty() {
        "Untitled community".to_string()
    } else {
        titles.join(" · ")
    };
    let noun = if size == 1 { "item" } else { "items" };
    let mut summary = format!("{size} {noun} centred on {}.", titles.join(", "));
    if !terms.is_empty() {
        summary.push_str(&format!(" Recurring themes: {}.", terms.join(", ")));
    }
    if bridges > 0 {
        summary.push_str(&format!(
            " {bridges} bridge {} link it to neighbouring communities.",
            if bridges == 1 { "item" } else { "items" }
        ));
    }
    (title, summary)
}

/// Places every node in space, near the others of its finest community.
pub fn positions(input: &CommunityInput, levels: &[HierarchyLevel]) -> Vec<Position3> {
    let Some(base) = levels.first() else {
        return Vec::new();
    };
    let base_groups = groups_of(&base.assignment);
    let layout_groups: Vec<CommunityGroup> = base_groups
        .iter()
        .enumerate()
        .map(|(index, members)| CommunityGroup {
            id: format!("g{index}"),
            label: String::new(),
            members: members.clone(),
        })
        .collect();
    let pairs: Vec<(usize, usize)> = input.edges.iter().map(|(a, b, _)| (*a, *b)).collect();
    layout_3d(input.nodes.len(), &pairs, &layout_groups).positions
}

/// Describes every community of every level.
///
/// `known_terms` holds the terms of communities, by id, whose members and their texts are the same
/// as before.
pub fn summarize(
    input: &CommunityInput,
    graph: &WeightedGraph,
    levels: &[HierarchyLevel],
    positions: &[Position3],
    known_terms: &HashMap<&str, &[String]>,
) -> Vec<CommunitySummary> {
    let words = Words::new(input);
    let ids_per_level: Vec<Vec<String>> = levels
        .iter()
        .map(|level| {
            groups_of(&level.assignment)
                .iter()
                .map(|members| {
                    let ids: Vec<String> =
                        members.iter().map(|m| input.nodes[*m].id.clone()).collect();
                    community_id(&input.workspace_id, level.level, &ids)
                })
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    for (depth, level) in levels.iter().enumerate() {
        let view = LevelView {
            input,
            graph,
            assignment: &level.assignment,
        };
        for (group, members) in groups_of(&level.assignment).iter().enumerate() {
            let central = view.central(members);
            let terms = known_terms
                .get(ids_per_level[depth][group].as_str())
                .map_or_else(|| words.top_terms(members), |terms| terms.to_vec());
            let bridge_ids = view.bridges(members);
            let (title, summary) =
                describe(input, &central, &terms, bridge_ids.len(), members.len());
            let scale = 1.0 / members.len().max(1) as f64;
            let centroid = members
                .iter()
                .fold(Position3::default(), |acc, m| Position3 {
                    x: acc.x + positions[*m].x * scale,
                    y: acc.y + positions[*m].y * scale,
                    z: acc.z + positions[*m].z * scale,
                });
            let mut node_types: BTreeMap<String, usize> = BTreeMap::new();
            for member in members {
                *node_types
                    .entry(input.nodes[*member].node_type.clone())
                    .or_insert(0) += 1;
            }
            let parent_id = levels.get(depth + 1).and_then(|parent| {
                members
                    .first()
                    .map(|m| ids_per_level[depth + 1][parent.assignment[*m]].clone())
            });
            out.push(CommunitySummary {
                community_id: ids_per_level[depth][group].clone(),
                level: level.level,
                parent_id,
                title,
                summary,
                member_count: members.len(),
                modularity_gain: view.modularity_gain(members),
                member_ids: central.iter().map(|m| input.nodes[*m].id.clone()).collect(),
                bridge_ids,
                centroid: CommunityCentroid {
                    x: centroid.x,
                    y: centroid.y,
                    z: centroid.z,
                },
                top_terms: terms,
                node_types,
            });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PersistOutcome {
    pub persisted: bool,
    pub rows: usize,
    pub reason: Option<String>,
}

fn table_exists(conn: &Connection) -> Result<bool, CoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='graph_communities'",
        [],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

pub fn persist_communities(
    conn: &Connection,
    result: &super::CommunityResult,
) -> Result<PersistOutcome, CoreError> {
    if !result.input.shared_only {
        return Ok(PersistOutcome {
            persisted: false,
            rows: 0,
            reason: Some(
                "viewer-private items are in scope; only the shared view is stored".into(),
            ),
        });
    }
    if !table_exists(conn)? {
        return Ok(PersistOutcome {
            persisted: false,
            rows: 0,
            reason: Some("graph_communities table is not present in this brain".into()),
        });
    }
    conn.execute(
        "DELETE FROM graph_communities WHERE workspace_id = ?1",
        [&result.input.workspace_id],
    )?;
    let mut statement = conn.prepare(
        "INSERT OR REPLACE INTO graph_communities
            (community_id, workspace_id, level, parent_id, title, summary, member_count,
             modularity_gain, member_ids_json, bridge_ids_json, centroid_json, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )?;
    for summary in &result.summaries {
        statement.execute(rusqlite::params![
            summary.community_id,
            result.input.workspace_id,
            summary.level as i64,
            summary.parent_id,
            summary.title,
            summary.summary,
            summary.member_count as i64,
            summary.modularity_gain,
            serde_json::to_string(&summary.member_ids).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&summary.bridge_ids).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&summary.centroid).unwrap_or_else(|_| "{}".into()),
            result.computed_at,
        ])?;
    }
    Ok(PersistOutcome {
        persisted: true,
        rows: result.summaries.len(),
        reason: None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedCommunity {
    pub community_id: String,
    pub level: usize,
    pub title: String,
    pub summary: String,
    pub member_ids: Vec<String>,
}

pub fn load_persisted(
    conn: &Connection,
    workspace_id: &str,
) -> Result<Vec<PersistedCommunity>, CoreError> {
    if !table_exists(conn)? {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(
        "SELECT community_id, level, title, summary, member_ids_json FROM graph_communities
         WHERE workspace_id = ?1 ORDER BY level ASC, community_id ASC",
    )?;
    let rows = statement.query_map([workspace_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)? as usize,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (community_id, level, title, summary, members) = row?;
        out.push(PersistedCommunity {
            community_id,
            level,
            title,
            summary,
            member_ids: serde_json::from_str(&members).unwrap_or_default(),
        });
    }
    Ok(out)
}
