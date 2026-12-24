use std::path::Path;
use std::time::UNIX_EPOCH;

use axum::response::Response;
use lattice_graph_store::graph_write::clock::local_iso_for;
use serde_json::{json, Value};

use super::super::{tool_err, TemporalCandidate, TemporalSort, ToolsState};

pub(super) const CANDIDATE_CAP: usize = 100;

pub(super) fn search_text(state: &ToolsState, query: &str, sort: Option<TemporalSort>) -> String {
    match (sort, state.temporal_ranker.as_ref()) {
        (Some(sort), Some(ranker)) => ranker.search_text(query, sort),
        _ => query.to_string(),
    }
}

fn modified_iso(path: &Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let secs = modified.duration_since(UNIX_EPOCH).ok()?.as_secs();
    local_iso_for(i64::try_from(secs).ok()?)
}

pub(super) fn apply_ranking(
    state: &ToolsState,
    result: &mut Value,
    mut items: Vec<Value>,
    query: &str,
    sort: Option<TemporalSort>,
    max_results: usize,
) -> Result<(), Response> {
    let Some(sort) = sort else {
        items.truncate(max_results);
        result["results"] = Value::Array(items);
        return Ok(());
    };
    let mut candidates = Vec::with_capacity(items.len());
    for (slot, item) in items.iter_mut().enumerate() {
        let updated = item
            .get("path")
            .and_then(Value::as_str)
            .and_then(|path| modified_iso(Path::new(path)));
        item["updated_at"] = json!(updated);
        let id = item
            .get("relative_path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let score = item.get("score").and_then(Value::as_f64).unwrap_or(1.0);
        candidates.push(TemporalCandidate {
            slot,
            id,
            score,
            updated_at: updated,
        });
    }
    if let Some(ranker) = &state.temporal_ranker {
        let ranked = ranker
            .rank(query, sort, candidates, max_results)
            .map_err(|_| tool_err("Knowledge search failed."))?;
        let mut slots: Vec<Option<Value>> = items.into_iter().map(Some).collect();
        let ordered: Vec<Value> = ranked
            .entries
            .into_iter()
            .filter_map(|entry| {
                let mut item = slots.get_mut(entry.slot)?.take()?;
                item["status"] = entry.status;
                Some(item)
            })
            .collect();
        result["results"] = Value::Array(ordered);
        result["sort_by"] = json!(ranked.sort);
        result["temporal"] = ranked.report;
        return Ok(());
    }
    let mut order: Vec<(usize, f64, Option<String>)> = candidates
        .into_iter()
        .map(|c| (c.slot, c.score, c.updated_at))
        .collect();
    if matches!(sort, TemporalSort::Newest | TemporalSort::Auto) {
        order.sort_by(|a, b| {
            b.2.cmp(&a.2)
                .then_with(|| b.1.total_cmp(&a.1))
                .then_with(|| a.0.cmp(&b.0))
        });
    }
    let mut slots: Vec<Option<Value>> = items.into_iter().map(Some).collect();
    let ordered: Vec<Value> = order
        .into_iter()
        .take(max_results)
        .filter_map(|(slot, _, _)| {
            let mut item = slots.get_mut(slot)?.take()?;
            item["status"] = json!("active");
            Some(item)
        })
        .collect();
    result["results"] = Value::Array(ordered);
    result["sort_by"] = json!(sort.as_str());
    Ok(())
}
