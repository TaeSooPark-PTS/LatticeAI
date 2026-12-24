//! Formulas, legal clauses, citations and sheet audits of stored documents.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::{RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use lattice_base::pytext::safe_loads;
use lattice_base::store::CoreError;
use lattice_graph_store::temporal_state::node_temporal_states;
use lattice_ingest_pipeline::korean_structure::ClausePath;
use lattice_ingest_pipeline::math::{find_meaning, find_symbol, parse_latex, Math};
use lattice_search::clock::naive_local_now;
use lattice_search::service::Scope;
use rusqlite::{params, params_from_iter, Connection};
use serde_json::{json, Map, Value};

use crate::knowledge_graph_api::{filter_scoped, read};
use crate::search_api::{detail, ok, Query, RetrievalApiState};

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/knowledge-graph/document-parts"),
    ("GET", "/knowledge-graph/formulas"),
    ("GET", "/knowledge-graph/clauses"),
];

/// The most formulas or clauses that one answer holds.
const MAX_ANSWER: usize = 200;
/// The most formulas that one symbol search reads. More of them are reported as not searched.
const MAX_SEARCHED: usize = 20_000;

pub fn router(state: Arc<RetrievalApiState>) -> Router {
    Router::new()
        .route("/knowledge-graph/document-parts", get(document_parts))
        .route("/knowledge-graph/formulas", get(formulas))
        .route("/knowledge-graph/clauses", get(clauses))
        .with_state(state)
}

fn part(id: String, title: String, metadata: Option<String>) -> Value {
    let mut fields = safe_loads(metadata.as_deref());
    fields.insert("id".into(), json!(id));
    fields.insert("title".into(), json!(title));
    Value::Object(fields)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn index(value: &Value) -> u64 {
    value
        .get("index")
        .or_else(|| value.get("start"))
        .and_then(Value::as_u64)
        .unwrap_or(u64::MAX)
}

fn parts_of(conn: &Connection, document: &str, node_type: &str) -> Result<Vec<Value>, CoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id, title, metadata_json FROM nodes WHERE type = ?1 \
         AND json_extract(metadata_json, '$.source_node') = ?2 ORDER BY id",
    )?;
    let mut parts = statement
        .query_map(params![node_type, document], |row| {
            Ok(part(row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    parts.sort_by_key(index);
    Ok(parts)
}

/// Every part that this document replaced, with what became of it.
fn revision(conn: &Connection, document: &str, clauses: &[Value]) -> Result<Value, CoreError> {
    let replaced: Vec<String> = conn
        .prepare_cached(
            "SELECT to_node FROM edges WHERE from_node = ?1 AND type = 'SUPERSEDES' \
             AND to_node IN (SELECT id FROM nodes WHERE type = 'Document') ORDER BY to_node",
        )?
        .query_map([document], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    if replaced.is_empty() {
        return Ok(Value::Null);
    }
    let mut changes = Vec::new();
    let mut before = BTreeSet::new();
    let mut unchanged = 0usize;
    for prior in &replaced {
        for old in parts_of(conn, prior, "LegalClause")? {
            let link: Option<(String, String)> = conn
                .prepare_cached(
                    "SELECT from_node, json_extract(metadata_json, '$.change') FROM edges \
                     WHERE to_node = ?1 AND type = 'SUPERSEDES' \
                     AND (from_node = ?2 OR from_node IN (SELECT id FROM nodes \
                          WHERE json_extract(metadata_json, '$.source_node') = ?2)) LIMIT 1",
                )?
                .query_map([text(&old, "id"), document], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })?
                .next()
                .transpose()?;
            let Some((next, change)) = link else { continue };
            before.insert(text(&old, "citation").to_string());
            if change == "unchanged" {
                unchanged += 1;
                continue;
            }
            let after = clauses.iter().find(|clause| text(clause, "id") == next);
            changes.push(json!({
                "change": change,
                "citation": text(&old, "citation"),
                "heading": old.get("heading"),
                "before": text(&old, "text"),
                "after": after.map(|clause| text(clause, "text")),
            }));
        }
    }
    if before.is_empty() {
        return Ok(Value::Null);
    }
    for clause in clauses {
        let citation = text(clause, "citation");
        let certain = clause.get("citable").and_then(Value::as_bool) == Some(true);
        if certain && !before.contains(citation) {
            changes.push(json!({
                "change": "added",
                "citation": citation,
                "heading": clause.get("heading"),
                "before": null,
                "after": text(clause, "text"),
            }));
        }
    }
    let total = changes.len();
    changes.truncate(MAX_ANSWER);
    Ok(json!({
        "replaced": replaced,
        "unchanged": unchanged,
        "changes": changes,
        "changes_total": total,
    }))
}

/// The parts of one document, or `None` when the viewer may not see it.
pub fn parts_payload(
    conn: &Connection,
    document: &str,
    scope: &Scope,
) -> Result<Option<Value>, CoreError> {
    let visible = filter_scoped(conn, vec![json!({"id": document})], scope)?;
    let found = conn
        .prepare_cached(
            "SELECT title, metadata_json FROM nodes WHERE id = ?1 AND type = 'Document'",
        )?
        .query_map([document], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .next()
        .transpose()?;
    let Some((title, metadata)) = found.filter(|_| !visible.is_empty()) else {
        return Ok(None);
    };
    let metadata = safe_loads(metadata.as_deref());
    let audit = metadata
        .get("sheet_audit")
        .or_else(|| metadata.get("structure")?.get("sheet_audit"))
        .cloned()
        .unwrap_or(Value::Null);
    let clauses = parts_of(conn, document, "LegalClause")?;
    let revision = revision(conn, document, &clauses)?;
    let mut answer = Map::new();
    answer.insert("document_id".into(), json!(document));
    answer.insert("title".into(), json!(title));
    answer.insert("sheet_audit".into(), audit);
    answer.insert("revision".into(), revision);
    let mut totals = Map::new();
    for (name, mut parts) in [
        ("formulas", parts_of(conn, document, "Formula")?),
        ("clauses", clauses),
        ("court_cases", parts_of(conn, document, "CourtCase")?),
        ("footnotes", parts_of(conn, document, "Footnote")?),
        (
            "bibliography",
            parts_of(conn, document, "BibliographyEntry")?,
        ),
    ] {
        totals.insert(name.into(), json!(parts.len()));
        parts.truncate(MAX_ANSWER);
        answer.insert(name.into(), Value::Array(parts));
    }
    answer.insert("totals".into(), Value::Object(totals));
    Ok(Some(Value::Object(answer)))
}

/// The current parts of one kind that the viewer may see, newest document first.
fn current_parts(
    conn: &Connection,
    node_type: &str,
    condition: &str,
    values: &[&str],
    limit: usize,
    scope: &Scope,
) -> Result<Vec<Value>, CoreError> {
    let mut statement = conn.prepare(&format!(
        "SELECT id, title, metadata_json FROM nodes WHERE type = '{node_type}' {condition} \
         ORDER BY updated_at DESC, id LIMIT {limit}"
    ))?;
    let parts = statement
        .query_map(params_from_iter(values), |row| {
            Ok(part(row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let ids: Vec<String> = parts.iter().map(|part| text(part, "id").into()).collect();
    let states = node_temporal_states(conn, &ids, naive_local_now())?;
    let current = parts
        .into_iter()
        .filter(|part| {
            !states
                .get(text(part, "id"))
                .is_some_and(|state| state.is_superseded())
        })
        .collect();
    filter_scoped(conn, current, scope)
}

fn formula(part: &Value) -> Option<Math> {
    let latex = text(part, "latex");
    if latex.is_empty() {
        return None;
    }
    let field = |key: &str| part.get(key).cloned().unwrap_or(Value::Null);
    Some(Math {
        format: serde_json::from_value(field("format")).ok()?,
        display: field("display").as_bool().unwrap_or(false),
        source: text(part, "source").to_string(),
        latex: latex.to_string(),
        tree: parse_latex(latex).0,
        label: None,
        place: serde_json::from_value(field("place")).ok()?,
        meanings: serde_json::from_value(field("meanings")).unwrap_or_default(),
        notes: Vec::new(),
    })
}

/// Finds formulas by a symbol in any notation or by the words that say what a symbol means.
pub fn formula_search(conn: &Connection, query: &str, scope: &Scope) -> Result<Value, CoreError> {
    let mut parts = current_parts(conn, "Formula", "", &[], MAX_SEARCHED + 1, scope)?;
    let complete = parts.len() <= MAX_SEARCHED;
    parts.truncate(MAX_SEARCHED);
    let read: Vec<(usize, Math)> = parts
        .iter()
        .enumerate()
        .filter_map(|(at, part)| Some((at, formula(part)?)))
        .collect();
    let mut matches = Vec::new();
    let mut seen = BTreeSet::new();
    let mut add = |at: usize, matched: Value| {
        if seen.insert(at) {
            let mut found = parts[at].clone();
            if let Some(object) = found.as_object_mut() {
                object.insert("matched".into(), matched);
            }
            matches.push(found);
        }
    };
    let symbols = find_symbol(read.iter().map(|(_, math)| math), query);
    for found in symbols.iter().filter(|found| found.exact) {
        add(
            read[found.formula].0,
            json!({"by": "symbol", "exact": true}),
        );
    }
    for (at, meaning) in find_meaning(read.iter().map(|(_, math)| math), query) {
        add(
            read[at].0,
            json!({"by": "meaning", "symbol": meaning.symbol, "meaning": meaning.meaning}),
        );
    }
    for found in symbols.iter().filter(|found| !found.exact) {
        add(
            read[found.formula].0,
            json!({"by": "symbol", "exact": false}),
        );
    }
    let total = matches.len();
    matches.truncate(MAX_ANSWER);
    Ok(json!({"query": query, "matches": matches, "total": total, "complete": complete}))
}

/// Finds the clause with exactly this address.
///
/// `certain` is only true for a single clause whose number nothing speaks against. All other
/// clauses are candidates and must not be cited as the source.
pub fn clause_lookup(
    conn: &Connection,
    citation: &str,
    law: &str,
    scope: &Scope,
) -> Result<Value, CoreError> {
    let wanted = ClausePath::parse(citation)
        .map_or_else(|| citation.trim().to_string(), |path| path.to_string());
    let found = current_parts(
        conn,
        "LegalClause",
        "AND json_extract(metadata_json, '$.citation') = ?1 \
         AND instr(replace(lower(json_extract(metadata_json, '$.law')), ' ', ''), ?2) > 0",
        &[&wanted, &law.to_lowercase().replace(' ', "")],
        MAX_ANSWER,
        scope,
    )?;
    let certain = matches!(found.as_slice(), [only]
        if only.get("citable").and_then(Value::as_bool) == Some(true));
    Ok(json!({"citation": wanted, "certain": certain, "clauses": found}))
}

async fn document_parts(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let scope = match state.guard(&headers) {
        Ok((_, scope)) => scope,
        Err(refusal) => return refusal,
    };
    let document = match Query::parse(raw.as_deref()).require_str("document_id") {
        Ok(document) => document,
        Err(refusal) => return refusal,
    };
    match read(&state, move |conn| parts_payload(conn, &document, &scope)).await {
        Ok(Some(value)) => ok(&value),
        Ok(None) => detail(404, "document not found"),
        Err(refusal) => refusal,
    }
}

async fn formulas(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let scope = match state.guard(&headers) {
        Ok((_, scope)) => scope,
        Err(refusal) => return refusal,
    };
    let query = match Query::parse(raw.as_deref()).require_str("q") {
        Ok(query) => query,
        Err(refusal) => return refusal,
    };
    match read(&state, move |conn| formula_search(conn, &query, &scope)).await {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

async fn clauses(
    State(state): State<Arc<RetrievalApiState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let scope = match state.guard(&headers) {
        Ok((_, scope)) => scope,
        Err(refusal) => return refusal,
    };
    let query = Query::parse(raw.as_deref());
    let citation = match query.require_str("citation") {
        Ok(citation) => citation,
        Err(refusal) => return refusal,
    };
    let law = query.str_or("law", "");
    match read(&state, move |conn| {
        clause_lookup(conn, &citation, &law, &scope)
    })
    .await
    {
        Ok(value) => ok(&value),
        Err(refusal) => refusal,
    }
}

#[cfg(test)]
mod tests;
