use rusqlite::{ToSql, Transaction};
use serde_json::Value;

use lattice_base::pytext::safe_loads;
use lattice_base::store::CoreError;

use super::taxonomy::{edge_type_from_legacy, node_type_from_legacy};
use super::{pyaux::py_dumps, pyaux::py_str, pyaux::truthy};
use lattice_base::runtime::sha256_text;

pub(crate) struct NodeProjection<'a> {
    pub node_id: &'a str,
    pub node_type: &'a str,
    pub title: &'a str,
    pub summary: Option<&'a str>,
    pub metadata_json: Option<&'a str>,
    pub created_at: Option<&'a str>,
    pub updated_at: &'a str,
    pub owner: Option<&'a str>,
    pub workspace_id: Option<&'a str>,
    pub visibility: Option<&'a str>,
}

pub(crate) struct EdgeProjection<'a> {
    pub from_node: &'a str,
    pub to_node: &'a str,
    pub edge_type: &'a str,
    pub weight: f64,
    pub metadata_json: Option<&'a str>,
    pub edge_id: Option<&'a str>,
    pub created_at: Option<&'a str>,
    pub legacy_type: Option<&'a str>,
}

pub(crate) fn project_node_v2(
    txn: &Transaction<'_>,
    spec: &NodeProjection<'_>,
) -> Result<(), CoreError> {
    let ts = spec.updated_at;
    let norm_type = node_type_from_legacy(spec.node_type);
    let meta = spec
        .metadata_json
        .map(|raw| safe_loads(Some(raw)))
        .unwrap_or_default();
    let owner = first_truthy(&[
        spec.owner
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        truthy_str(meta.get("user_email")),
        truthy_str(meta.get("owner")),
    ]);
    let workspace_id = first_truthy(&[
        spec.workspace_id
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        truthy_str(meta.get("workspace_id")),
    ]);
    let visibility = match spec.visibility.filter(|value| !value.is_empty()) {
        Some(value) => value.to_string(),
        None => if workspace_id.is_none() {
            "legacy"
        } else {
            "workspace"
        }
        .to_string(),
    };
    txn.prepare_cached(
        "INSERT INTO nodes_v2(id, type, legacy_type, label, summary, attrs, 
                              owner_id, workspace_id, visibility, 
                              created_at, updated_at, importance_score) 
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0.0) 
         ON CONFLICT(id) DO UPDATE SET 
           type=excluded.type, legacy_type=excluded.legacy_type, 
           label=excluded.label, summary=excluded.summary, 
           attrs=excluded.attrs, updated_at=excluded.updated_at, 
           owner_id=COALESCE(excluded.owner_id, nodes_v2.owner_id), 
           workspace_id=COALESCE(excluded.workspace_id, nodes_v2.workspace_id), 
           visibility=CASE WHEN excluded.visibility != 'legacy' 
                           THEN excluded.visibility 
                           ELSE nodes_v2.visibility END",
    )?
    .execute(rusqlite::params![
        spec.node_id,
        norm_type,
        spec.node_type,
        spec.title,
        spec.summary,
        spec.metadata_json.unwrap_or("{}"),
        owner,
        workspace_id,
        visibility,
        spec.created_at.unwrap_or(ts),
        ts,
    ])?;
    Ok(())
}

pub(crate) fn project_edge_v2(
    txn: &Transaction<'_>,
    spec: &EdgeProjection<'_>,
) -> Result<(), CoreError> {
    let explicit_legacy_type = spec.legacy_type.is_some();
    let mut leg_type = spec
        .legacy_type
        .map(str::to_string)
        .unwrap_or_else(|| spec.edge_type.to_string());
    if !leg_type.is_empty() && edge_type_from_legacy(&leg_type) == leg_type {
        leg_type = String::new();
    }
    let norm_type = edge_type_from_legacy(spec.edge_type);
    let eid = if explicit_legacy_type && !leg_type.is_empty() {
        format!(
            "edge:{}",
            &sha256_text(&format!(
                "{}|{}|{}|{}",
                spec.from_node, norm_type, spec.to_node, leg_type
            ))[..24]
        )
    } else {
        match spec.edge_id {
            Some(id) => id.to_string(),
            None => format!(
                "edge:{}",
                &sha256_text(&format!("{}|{norm_type}|{}", spec.from_node, spec.to_node))[..24]
            ),
        }
    };
    let meta_str = spec.metadata_json.unwrap_or("{}");
    let meta = safe_loads(Some(meta_str));
    let confidence = meta
        .get("confidence")
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let created_by = meta
        .get("created_by")
        .or_else(|| meta.get("relation_status"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("legacy");
    let valid_from = meta
        .get("valid_from")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let valid_to = meta
        .get("valid_to")
        .or_else(|| meta.get("valid_until"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let superseded_by = meta
        .get("superseded_by")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let initial_evidence: Vec<String> = meta
        .get("supporting_sources")
        .or_else(|| meta.get("evidence"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let evidence_json = serde_json::to_string(&initial_evidence).unwrap_or_else(|_| "[]".into());
    let created_at = spec.created_at.unwrap_or("");
    txn.prepare_cached(
        "INSERT INTO edges_v2(id, source, target, type, legacy_type, weight,
                              confidence, evidence, metadata, created_by, created_at,
                              valid_from, valid_to, superseded_by)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(source, target, type, legacy_type) DO UPDATE SET
           weight=max(edges_v2.weight, excluded.weight),
           confidence=max(edges_v2.confidence, excluded.confidence),
           evidence=CASE
             WHEN excluded.evidence != '[]' AND edges_v2.evidence = '[]' THEN excluded.evidence
             ELSE edges_v2.evidence
           END,
           metadata=excluded.metadata,
           valid_from=COALESCE(excluded.valid_from, edges_v2.valid_from),
           valid_to=COALESCE(excluded.valid_to, edges_v2.valid_to),
           superseded_by=COALESCE(excluded.superseded_by, edges_v2.superseded_by)
         ON CONFLICT(id) DO UPDATE SET
           weight=max(edges_v2.weight, excluded.weight),
           confidence=max(edges_v2.confidence, excluded.confidence),
           evidence=CASE
             WHEN excluded.evidence != '[]' AND edges_v2.evidence = '[]' THEN excluded.evidence
             ELSE edges_v2.evidence
           END,
           metadata=excluded.metadata,
           valid_from=COALESCE(excluded.valid_from, edges_v2.valid_from),
           valid_to=COALESCE(excluded.valid_to, edges_v2.valid_to),
           superseded_by=COALESCE(excluded.superseded_by, edges_v2.superseded_by)",
    )?
    .execute(rusqlite::params![
        eid,
        spec.from_node,
        spec.to_node,
        norm_type,
        leg_type,
        spec.weight,
        confidence,
        evidence_json,
        meta_str,
        created_by,
        created_at,
        valid_from,
        valid_to,
        superseded_by,
    ])?;
    let row_id: Option<String> = txn
        .query_row(
            "SELECT id FROM edges_v2
             WHERE (source=?1 AND target=?2 AND type=?3 AND legacy_type=?4) OR id=?5
             ORDER BY id=?5 LIMIT 1",
            rusqlite::params![spec.from_node, spec.to_node, norm_type, leg_type, eid],
            |row| row.get(0),
        )
        .ok();
    if let Some(row_id) = row_id {
        let source = meta.get("source").cloned().unwrap_or(Value::Null);
        txn.prepare_cached("INSERT INTO edge_occurrences(edge_id, observed_at, weight, source) VALUES (?, ?, ?, ?)")?.execute(rusqlite::params![row_id, created_at, spec.weight, JsonScalar(&source)])?;
    }
    Ok(())
}

pub(crate) fn delete_nodes_v2(txn: &Transaction<'_>, ids: &[String]) -> Result<(), CoreError> {
    if ids.is_empty() {
        return Ok(());
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let params: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    txn.execute(
        &format!("DELETE FROM nodes_v2 WHERE id IN ({placeholders})"),
        params.as_slice(),
    )?;
    Ok(())
}

pub(crate) struct JsonScalar<'a>(pub &'a Value);

impl ToSql for JsonScalar<'_> {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        use rusqlite::types::{ToSqlOutput, ValueRef};
        Ok(match self.0 {
            Value::Null => ToSqlOutput::Borrowed(ValueRef::Null),
            Value::Bool(flag) => ToSqlOutput::from(i64::from(*flag)),
            Value::Number(number) => match number.as_i64() {
                Some(value) => ToSqlOutput::from(value),
                None => ToSqlOutput::from(number.as_f64().unwrap_or(0.0)),
            },
            Value::String(text) => ToSqlOutput::Borrowed(ValueRef::Text(text.as_bytes())),
            other => ToSqlOutput::from(py_dumps(other)),
        })
    }
}

fn truthy_str(value: Option<&Value>) -> Option<String> {
    value.filter(|value| truthy(value)).map(py_str)
}

fn first_truthy(candidates: &[Option<String>]) -> Option<String> {
    candidates.iter().flatten().next().cloned()
}
