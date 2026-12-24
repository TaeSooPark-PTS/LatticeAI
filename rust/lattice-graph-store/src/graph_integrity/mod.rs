mod checks;
mod derived;
mod scoped;
mod store_repair;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use lattice_base::store::CoreError;

pub use derived::{find_store_damage, rebuild_derived, StoreDamage};
pub use store_repair::{awaiting_decision, repair_store, StoreRepair};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IntegritySeverity {
    Critical,
    Warning,
    Info,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RepairSafety {
    SafeAuto,
    RequiresApproval,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum IntegrityIssueKind {
    SqliteCorruption,
    ForeignKeyViolation,
    DanglingEdge,
    DanglingEdgeV2,
    DanglingEdgeOccurrence,
    MissingProvenance,
    OrphanChunk,
    OrphanVector,
    OrphanProvenance,
    DuplicateNaturalKey,
    CrossWorkspaceLeak,
    MissingFilePath,
    IndexDriftV2,
    IndexDriftFts,
    IndexDriftVector,
    CyclicRelationship,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IntegrityFinding {
    pub kind: IntegrityIssueKind,
    pub severity: IntegritySeverity,
    pub safety: RepairSafety,
    pub count: usize,
    pub sample_ids: Vec<String>,
    pub detail: String,
    pub recommended_action: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IntegrityReport {
    pub healthy: bool,
    pub sqlite_integrity_ok: bool,
    pub foreign_key_violations: usize,
    pub total_issues: usize,
    pub critical_issues: usize,
    pub warning_issues: usize,
    pub findings: Vec<IntegrityFinding>,
    pub counts_by_kind: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepairBlastRadius {
    pub rows_deleted: usize,
    pub rows_updated: usize,
    pub tables_touched: Vec<String>,
    pub safe_auto_actions: usize,
    pub approval_gated_actions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlannedRepairAction {
    pub action_id: String,
    pub kind: IntegrityIssueKind,
    pub safety: RepairSafety,
    pub estimated_rows: usize,
    pub description: String,
    pub will_execute: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepairPlan {
    pub dry_run: bool,
    pub blast_radius: RepairBlastRadius,
    pub actions: Vec<PlannedRepairAction>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepairOptions {
    pub dry_run: bool,
    pub approved_actions: BTreeSet<String>,
    pub backup_path: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RepairExecutionResult {
    pub dry_run: bool,
    pub backup_created: Option<String>,
    pub plan: RepairPlan,
    pub executed_actions: Vec<String>,
    pub skipped_approval_actions: Vec<String>,
    pub rows_repaired: usize,
    pub post_check_total_issues: usize,
}

const DAG_EDGE_TYPES: &[&str] = &[
    "SUPERSEDES",
    "PART_OF",
    "DEPENDS_ON",
    "VERSION_OF",
    "DERIVED_FROM",
];

const PROVENANCE_REQUIRED_TYPES: &[&str] = &["Document", "File", "Fact", "Decision", "Claim"];

fn table_exists(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type IN ('table','view') AND name = ?1 LIMIT 1",
        params![table],
        |_| Ok(()),
    )
    .is_ok()
}

fn collect_string_col(conn: &Connection, sql: &str) -> Result<Vec<String>, CoreError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

fn collect_string_col_param(
    conn: &Connection,
    sql: &str,
    param: &str,
) -> Result<Vec<String>, CoreError> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt
        .query_map(params![param], |r| r.get::<_, String>(0))?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

fn push_finding(
    findings: &mut Vec<IntegrityFinding>,
    kind: IntegrityIssueKind,
    severity: IntegritySeverity,
    safety: RepairSafety,
    ids: Vec<String>,
    detail: String,
    recommended_action: &str,
) {
    if ids.is_empty() {
        return;
    }
    let count = ids.len();
    let sample_ids = ids.into_iter().take(12).collect();
    findings.push(IntegrityFinding {
        kind,
        severity,
        safety,
        count,
        sample_ids,
        detail,
        recommended_action: recommended_action.to_string(),
    });
}

fn detect_cycles(edges: &[(String, String, String)]) -> Vec<String> {
    let mut adj: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
    for (edge_id, u, v) in edges {
        adj.entry(u.as_str())
            .or_default()
            .push((v.as_str(), edge_id.as_str()));
    }
    let mut state: HashMap<&str, u8> = HashMap::new();
    let mut cycle_edges: BTreeSet<String> = BTreeSet::new();

    fn dfs<'a>(
        node: &'a str,
        adj: &HashMap<&'a str, Vec<(&'a str, &'a str)>>,
        state: &mut HashMap<&'a str, u8>,
        cycle_edges: &mut BTreeSet<String>,
    ) {
        state.insert(node, 1);
        if let Some(neighbors) = adj.get(node) {
            for &(next, eid) in neighbors {
                match state.get(next).copied().unwrap_or(0) {
                    1 => {
                        cycle_edges.insert(eid.to_string());
                    }
                    0 => dfs(next, adj, state, cycle_edges),
                    _ => {}
                }
            }
        }
        state.insert(node, 2);
    }

    let nodes: Vec<&str> = adj.keys().copied().collect();
    for node in nodes {
        if state.get(node).copied().unwrap_or(0) == 0 {
            dfs(node, &adj, &mut state, &mut cycle_edges);
        }
    }
    cycle_edges.into_iter().collect()
}

pub fn check_graph_integrity(conn: &Connection) -> Result<IntegrityReport, CoreError> {
    check_graph_integrity_scoped(conn, None)
}

pub fn check_graph_integrity_scoped(
    conn: &Connection,
    workspace_id: Option<&str>,
) -> Result<IntegrityReport, CoreError> {
    let ws = workspace_id.map(str::trim).filter(|s| !s.is_empty());
    let mut findings = Vec::new();

    let (sqlite_integrity_ok, foreign_key_violations) =
        checks::check_storage(conn, ws, &mut findings)?;
    scoped::check_workspace(conn, ws, &mut findings)?;
    let mut counts_by_kind = BTreeMap::new();
    let mut critical_issues = 0usize;
    let mut warning_issues = 0usize;
    let mut total_issues = 0usize;
    for f in &findings {
        let key = serde_json::to_value(f.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| format!("{:?}", f.kind));
        *counts_by_kind.entry(key).or_insert(0) += f.count;
        total_issues += f.count;
        match f.severity {
            IntegritySeverity::Critical => critical_issues += f.count,
            IntegritySeverity::Warning => warning_issues += f.count,
            IntegritySeverity::Info => {}
        }
    }

    Ok(IntegrityReport {
        healthy: critical_issues == 0 && warning_issues == 0 && sqlite_integrity_ok,
        sqlite_integrity_ok,
        foreign_key_violations,
        total_issues,
        critical_issues,
        warning_issues,
        findings,
        counts_by_kind,
    })
}

mod repair;
pub use repair::{execute_integrity_repair, plan_integrity_repair};
