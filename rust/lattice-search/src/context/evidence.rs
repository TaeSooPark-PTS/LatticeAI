//! Allocates a turn's evidence budget across distinct sources and their visible graph links.

use super::*;
use lattice_base::tokens::TokenPrefix;
use lattice_graph_store::bm25_stats::{extract_query_terms, QueryTerm, TermKind};

const MAX_QUERY_TERMS: usize = 20;
const MIN_EXCERPT: usize = 24;
const MAX_LINKS: usize = 6;

fn terms(query: &str) -> Vec<QueryTerm> {
    let content = crate::query_plan::content_terms(query).join(" ");
    let mut seen = BTreeSet::new();
    extract_query_terms(&content)
        .into_iter()
        .filter(|term| term.kind != TermKind::Gram && seen.insert(term.token.clone()))
        .take(MAX_QUERY_TERMS)
        .collect()
}

fn excerpt(body: &str, budget: usize, query: &[QueryTerm]) -> String {
    if estimate_tokens(body) <= budget {
        return body.to_owned();
    }
    if query.is_empty() || budget < MIN_EXCERPT {
        return truncate_to_tokens(body, budget);
    }
    let chars: Vec<char> = body.chars().collect();
    let prefix = TokenPrefix::new(&chars);
    let width = budget - 2;
    let mut best = (0, 0);
    let mut best_score = 0.0;
    let mut start = 0;
    loop {
        let end = prefix.advance(start, width);
        let window = chars[start..end].iter().collect::<String>().to_lowercase();
        let score = query
            .iter()
            .filter_map(|term| {
                let at = window.find(&term.token)?;
                let center = (at + term.token.len() / 2) as f64 / window.len().max(1) as f64;
                Some(term.boost * (1.0 - 0.3 * (0.5 - center).abs()))
            })
            .sum::<f64>();
        if score > best_score || start == 0 {
            best = (start, end);
            best_score = score;
        }
        if end == chars.len() {
            break;
        }
        start = prefix.advance(start, width / 2).max(start + 1);
    }
    let (start, end) = best;
    let mut text = String::new();
    if start > 0 {
        text.push('…');
    }
    text.extend(&chars[start..end]);
    if end < chars.len() {
        text.push('…');
    }
    text
}

struct Entry<'a> {
    source: Passage<'a>,
    heading: String,
    cost: usize,
    desired: usize,
}

type Edge = (String, String, String);

fn stored_edges(conn: &Connection, ids: &[&str]) -> rusqlite::Result<Vec<Edge>> {
    let Some(layout) = crate::bm25::detect_edge_columns(conn) else {
        return Ok(Vec::new());
    };
    if ids.len() < 2 || ids.len() > 64 {
        return Ok(Vec::new());
    }
    let marks = (1..=ids.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let (src, dst, kind) = (layout.src_col, layout.dst_col, layout.rel_col);
    let sql=format!("SELECT DISTINCT {src},{dst},{kind} FROM edges WHERE {src} IN ({marks}) AND {dst} IN ({marks}) AND {kind} IS NOT NULL ORDER BY 1,2,3 LIMIT 128");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(ids), |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })?;
    rows.collect()
}

fn relationships(
    conn: &Connection,
    entries: &[Entry<'_>],
    mut remaining: usize,
) -> (Vec<String>, usize) {
    let titles: BTreeMap<_, _> = entries
        .iter()
        .filter_map(|entry| {
            let item = entry.source.item;
            let status = item["temporal"]["status"]
                .as_str()
                .or_else(|| item["status"].as_str())
                .unwrap_or("active");
            if status != "active" {
                return None;
            }
            Some((item["id"].as_str()?, entry.source.title.as_str()))
        })
        .collect();
    let mut candidates =
        stored_edges(conn, &titles.keys().copied().collect::<Vec<_>>()).unwrap_or_default();
    for entry in entries {
        for context in entry.source.item["graph_context"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let edge = &context["relationship"];
            let (Some(from), Some(to), Some(kind)) = (
                edge["from"].as_str(),
                edge["to"].as_str(),
                edge["type"].as_str(),
            ) else {
                continue;
            };
            if [from, to].contains(&entry.source.item["id"].as_str().unwrap_or_default()) {
                candidates.push((from.into(), to.into(), kind.into()));
            }
        }
    }
    let conflict = crate::bm25::reasoning_paths::is_conflict_or_supersede_relation;
    candidates.sort_by(|a, b| conflict(&b.2).cmp(&conflict(&a.2)).then_with(|| a.cmp(b)));
    candidates.dedup();
    let mut lines = Vec::new();
    let mut conflicts = 0;
    for (from, to, kind) in candidates {
        let (Some(a), Some(b)) = (titles.get(from.as_str()), titles.get(to.as_str())) else {
            continue;
        };
        if a == b
            || kind.is_empty()
            || kind.len() > 64
            || !kind
                .chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-'))
        {
            continue;
        }
        conflicts += usize::from(conflict(&kind));
        let line = format!("- {a} --{kind}--> {b}");
        let cost = estimate_tokens(&line) + 1;
        if cost <= remaining && lines.len() < MAX_LINKS && !lines.contains(&line) {
            lines.push(line);
            remaining -= cost;
        }
    }
    (lines, conflicts)
}

pub(super) fn pack(
    conn: &Connection,
    rows: Vec<Passage<'_>>,
    query: &str,
    budget: usize,
) -> (Section, Value) {
    let mut section = Section {
        name: "Knowledge",
        source: "knowledge",
        content: String::new(),
        provenance: Vec::new(),
        truncated: false,
    };
    let overhead = estimate_tokens("\n\n[Knowledge]\n") + estimate_tokens(EVIDENCE_RULES);
    let mut free = budget.saturating_sub(overhead);
    let mut entries = Vec::new();
    for mut source in rows {
        source.title = truncate_to_tokens(&source.title.replace(['\n', '\r'], " "), 48);
        let sep = if source.body.is_empty() { "" } else { ": " };
        let heading = format!("- {} {}{sep}", evidence_label(source.item), source.title);
        let total = estimate_tokens(source.body);
        let desired = total.min(crate::context_parents::MAX_PARENT_TOKENS);
        let cost = desired.min(MIN_EXCERPT);
        let base = estimate_tokens(&heading) + 1 + cost;
        if base > free {
            section.truncated = true;
            continue;
        }
        free -= base;
        section.truncated |= desired < total;
        entries.push(Entry {
            source,
            heading,
            cost,
            desired,
        });
    }
    if entries.is_empty() {
        return (
            section,
            serde_json::json!({"sources":0,"links":0,"conflicts":0,"graph_rag":0}),
        );
    }
    let (links, conflicts) = relationships(conn, &entries, free.min(budget / 6));
    let structural = entries
        .iter()
        .filter(|entry| {
            entry.source.item["sources"]
                .as_array()
                .is_some_and(|channels| channels.iter().any(|channel| channel == "graph_rag"))
        })
        .count();
    let trace = serde_json::json!({"sources":entries.len(),"links":links.len(),"conflicts":conflicts,"graph_rag":structural});
    for link in &links {
        free -= estimate_tokens(link) + 1;
    }
    let mut order: Vec<_> = (0..entries.len()).collect();
    order.sort_by_key(|&index| entries[index].desired);
    let count = entries.len();
    for (i, index) in order.into_iter().enumerate() {
        let entry = &mut entries[index];
        let extra = (entry.desired - entry.cost).min(free / (count - i));
        free -= extra;
        entry.cost += extra;
    }
    let query = terms(query);
    let mut lines = vec![EVIDENCE_RULES.to_string()];
    for entry in entries {
        let mut line = entry.heading;
        let mut record = entry.source.record;
        if entry.cost < entry.desired || estimate_tokens(entry.source.body) > entry.cost {
            section.truncated = true;
            record["excerpt"] = Value::Bool(true);
        }
        line.push_str(&excerpt(entry.source.body, entry.cost, &query));
        lines.push(line);
        section.provenance.push(record);
    }
    lines.extend(links);
    section.content = lines.join("\n");
    (section, trace)
}
