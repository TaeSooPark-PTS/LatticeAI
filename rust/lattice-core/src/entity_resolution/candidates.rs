use super::*;
use crate::entity_resolution::{canonical_entity_key, ENTITY_NODE_TYPES};
use lattice_base::pytext::parse_iso;
use std::collections::{HashMap, HashSet};

pub fn normalized_levenshtein(a: &str, b: &str) -> f64 {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() && b_chars.is_empty() {
        return 1.0;
    }
    let max_len = a_chars.len().max(b_chars.len());
    if max_len == 0 {
        return 1.0;
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    1.0 - (prev[b_chars.len()] as f64 / max_len as f64)
}

fn token_jaccard(a: &str, b: &str) -> f64 {
    let ta: HashSet<String> = a
        .split(|c: char| !c.is_alphanumeric() && !('\u{AC00}'..='\u{D7A3}').contains(&c))
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    let tb: HashSet<String> = b
        .split(|c: char| !c.is_alphanumeric() && !('\u{AC00}'..='\u{D7A3}').contains(&c))
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    let inter = ta.intersection(&tb).count() as f64;
    let union = ta.union(&tb).count() as f64;
    inter / union
}

fn set_jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    inter / union
}

pub fn evaluate_merge_candidates(
    conn: &Connection,
    workspace_id: &str,
) -> Result<Vec<EntityMergeCandidate>, CoreError> {
    ensure_entity_resolution_tables(conn)?;
    let ws = workspace_id.trim();
    if ws.is_empty() {
        return Err(CoreError::InvalidRequest(
            "workspace_id is required for entity merge evaluation".to_string(),
        ));
    }
    let blocked = load_do_not_merge_pairs(conn)?;
    let allowed_types: HashSet<&str> = ENTITY_NODE_TYPES.iter().copied().collect();

    struct Row {
        id: String,
        node_type: String,
        title: String,
        key: String,
        created_epoch: Option<f64>,
        domain_hint: Option<String>,
    }

    let mut rows = Vec::new();
    let mut stmt = conn.prepare(
        "SELECT n.id, n.type, n.title, n.metadata_json, n.created_at,
                COALESCE(NULLIF(TRIM(v.workspace_id), ''), NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal')
         FROM nodes n
         LEFT JOIN nodes_v2 v ON v.id = n.id
         WHERE COALESCE(v.superseded_by, '') = ''
         ORDER BY n.id ASC",
    )?;
    for item in stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            r.get::<_, String>(5)?,
        ))
    })? {
        let (id, node_type, title, meta_raw, created_at, eff_ws) = item?;
        if eff_ws != ws || !allowed_types.contains(node_type.as_str()) {
            continue;
        }
        let key = canonical_entity_key(&title);
        if key.is_empty() {
            continue;
        }
        let meta: Value = serde_json::from_str(&meta_raw).unwrap_or_else(|_| json!({}));
        let domain_hint = meta
            .get("domain")
            .or_else(|| meta.get("organization"))
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        rows.push(Row {
            id,
            node_type,
            title,
            key,
            created_epoch: parse_iso(Some(&created_at)),
            domain_hint,
        });
    }

    let id_set: HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let mut neighbors: HashMap<String, HashSet<String>> = HashMap::new();
    let mut prov_docs: HashMap<String, HashSet<String>> = HashMap::new();
    let mut estmt = conn.prepare("SELECT from_node, to_node, type FROM edges")?;
    for row in estmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .filter_map(Result::ok)
    {
        let (u, v, et) = row;
        if et.eq_ignore_ascii_case("SAME_AS") {
            continue;
        }
        if id_set.contains(u.as_str()) {
            neighbors.entry(u.clone()).or_default().insert(v.clone());
            if !id_set.contains(v.as_str()) {
                prov_docs.entry(u.clone()).or_default().insert(v.clone());
            }
        }
        if id_set.contains(v.as_str()) {
            neighbors.entry(v.clone()).or_default().insert(u.clone());
            if !id_set.contains(u.as_str()) {
                prov_docs.entry(v.clone()).or_default().insert(u.clone());
            }
        }
    }

    let mut out = Vec::new();
    for i in 0..rows.len() {
        for j in (i + 1)..rows.len() {
            let a = &rows[i];
            let b = &rows[j];
            let pair_key = if a.id <= b.id {
                (a.id.clone(), b.id.clone())
            } else {
                (b.id.clone(), a.id.clone())
            };
            if blocked.contains(&pair_key) {
                continue;
            }
            let exact = a.key == b.key;
            let surface_sim = if exact {
                1.0
            } else {
                normalized_levenshtein(&a.key, &b.key)
            };
            let tok_jaccard = token_jaccard(&a.title, &b.title);
            if !exact && surface_sim < 0.78 && tok_jaccard < 0.60 {
                continue;
            }
            let same_type = a.node_type == b.node_type;
            let empty_set = HashSet::new();
            let prov_ov = set_jaccard(
                prov_docs.get(&a.id).unwrap_or(&empty_set),
                prov_docs.get(&b.id).unwrap_or(&empty_set),
            );
            let rel_ov = set_jaccard(
                neighbors.get(&a.id).unwrap_or(&empty_set),
                neighbors.get(&b.id).unwrap_or(&empty_set),
            );
            let temp_prox = match (a.created_epoch, b.created_epoch) {
                (Some(ea), Some(eb)) => {
                    let days = (ea - eb).abs() / 86_400.0;
                    (1.0 / (1.0 + days / 30.0)).clamp(0.0, 1.0)
                }
                _ => 0.5,
            };
            let conflicting_domain = match (&a.domain_hint, &b.domain_hint) {
                (Some(da), Some(db)) => da != db,
                _ => false,
            };
            let short_uncorroborated =
                a.key.chars().count() <= 4 && prov_ov == 0.0 && rel_ov == 0.0;
            let homonym_risk = !same_type || conflicting_domain || short_uncorroborated;

            let combined = (0.45 * surface_sim
                + 0.20 * tok_jaccard
                + 0.15 * prov_ov
                + 0.12 * rel_ov
                + 0.08 * temp_prox)
                .clamp(0.0, 1.0);

            let (decision, rationale) = if !same_type || conflicting_domain {
                (
                    MergeDecisionBand::RejectedHomonym,
                    format!(
                        "Homonym safeguard blocked merge ({} vs {}, domain conflict={}).",
                        a.node_type, b.node_type, conflicting_domain
                    ),
                )
            } else if exact && !short_uncorroborated && combined >= 0.65 {
                (
                    MergeDecisionBand::AutoMerge,
                    "Exact canonical match with compatible entity type and non-conflicting context."
                        .to_string(),
                )
            } else {
                (
                    MergeDecisionBand::ReviewCandidate,
                    if short_uncorroborated {
                        "Short name/acronym lacks shared provenance or graph context; requires review."
                            .to_string()
                    } else {
                        "Fuzzy/contextual candidate requires human review before merge.".to_string()
                    },
                )
            };

            out.push(EntityMergeCandidate {
                canonical_id: a.id.clone(),
                duplicate_id: b.id.clone(),
                canonical_title: a.title.clone(),
                duplicate_title: b.title.clone(),
                node_type: a.node_type.clone(),
                workspace_id: ws.to_string(),
                decision,
                signals: DisambiguationSignals {
                    exact_key_match: exact,
                    surface_similarity: surface_sim,
                    token_jaccard: tok_jaccard,
                    same_type,
                    provenance_overlap: prov_ov,
                    relational_overlap: rel_ov,
                    temporal_proximity: temp_prox,
                    combined_score: combined,
                    homonym_risk,
                },
                rationale,
            });
        }
    }
    Ok(out)
}
