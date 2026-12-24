use std::collections::{BTreeMap, BTreeSet};

use lattice_base::store::CoreError;
use lattice_store_api::graph::EdgeSpec;
use rusqlite::{params, Transaction};
use serde_json::{json, Map, Value};

use super::GraphWriter;

const SUPERSEDES: &str = "SUPERSEDES";
const PART_TYPES: &str = "'Formula', 'CourtCase', 'Footnote', 'BibliographyEntry'";

/// How the clauses of a statute differ from its previous revision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClauseRevision {
    pub unchanged: usize,
    pub amended: usize,
    pub added: usize,
    pub removed: usize,
    /// Clauses of the previous revision whose address was not certain, so nothing is said of them.
    pub uncertain: usize,
}

struct Clause {
    id: String,
    citation: Option<String>,
    hash: String,
}

fn clauses(txn: &Transaction<'_>, document_id: &str) -> Result<Vec<Clause>, CoreError> {
    let mut statement = txn.prepare_cached(
        "SELECT id, metadata_json FROM nodes \
         WHERE type = 'LegalClause' AND json_extract(metadata_json, '$.source_node') = ?1 \
         ORDER BY id",
    )?;
    let rows = statement.query_map(params![document_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (id, raw) = row?;
        let metadata: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        let text = |key: &str| {
            metadata
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let citable = metadata.get("citable").and_then(Value::as_bool) == Some(true);
        found.push(Clause {
            id,
            citation: Some(text("citation")).filter(|citation| citable && !citation.is_empty()),
            hash: text("text_hash"),
        });
    }
    Ok(found)
}

/// The clauses with an address that no other clause of the document has.
fn addressed(clauses: &[Clause]) -> BTreeMap<&str, &Clause> {
    let mut found = BTreeMap::new();
    let mut repeated = BTreeSet::new();
    for clause in clauses {
        if let Some(citation) = clause.citation.as_deref() {
            if found.insert(citation, clause).is_some() {
                repeated.insert(citation);
            }
        }
    }
    found.retain(|citation, _| !repeated.contains(citation));
    found
}

impl GraphWriter {
    /// Links the parts of the revision that `document_id` replaced to what took their place.
    ///
    /// A clause is only compared with the clause of the same certain address. The old parts stay
    /// readable and count as superseded.
    pub fn link_part_revision(&self, document_id: &str) -> Result<ClauseRevision, CoreError> {
        self.write_txn(|txn| {
            let mut outcome = ClauseRevision::default();
            let current = clauses(txn, document_id)?;
            for (table, target) in [("edges", "to_node"), ("edges_v2", "target")] {
                txn.execute(
                    &format!(
                        "DELETE FROM {table} WHERE type = '{SUPERSEDES}' AND {target} IN \
                         (SELECT id FROM nodes WHERE type IN ('LegalClause', {PART_TYPES}) \
                          AND json_extract(metadata_json, '$.source_node') = ?1)"
                    ),
                    params![document_id],
                )?;
            }
            let replaced: Vec<String> = txn
                .prepare_cached(
                    "SELECT to_node FROM edges WHERE from_node = ?1 AND type = 'SUPERSEDES' \
                     AND to_node IN (SELECT id FROM nodes WHERE type = 'Document') \
                     ORDER BY to_node",
                )?
                .query_map(params![document_id], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            let now = addressed(&current);
            let mut known = BTreeSet::new();
            let supersede = |from: String, to: String, change: &str| {
                let mut metadata = Map::new();
                metadata.insert("change".into(), json!(change));
                self.upsert_edge(
                    txn,
                    &EdgeSpec {
                        from_node: from,
                        to_node: to,
                        edge_type: SUPERSEDES.into(),
                        weight: 1.0,
                        metadata,
                        legacy_label: None,
                    },
                )
            };
            for prior_id in &replaced {
                let old_parts: Vec<String> = txn
                    .prepare_cached(&format!(
                        "SELECT id FROM nodes WHERE type IN ({PART_TYPES}) \
                         AND json_extract(metadata_json, '$.source_node') = ?1"
                    ))?
                    .query_map(params![prior_id], |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                for part in old_parts {
                    supersede(document_id.to_string(), part, "replaced")?;
                }
                let prior = clauses(txn, prior_id)?;
                let before = addressed(&prior);
                known.extend(before.keys().map(|citation| citation.to_string()));
                for clause in &prior {
                    let certain = clause
                        .citation
                        .as_deref()
                        .filter(|citation| before.contains_key(citation));
                    let next = certain.and_then(|citation| now.get(citation));
                    let (change, counter) = match (certain, next) {
                        (None, _) => ("uncertain", &mut outcome.uncertain),
                        (Some(_), None) => ("removed", &mut outcome.removed),
                        (Some(_), Some(next)) if next.hash == clause.hash => {
                            ("unchanged", &mut outcome.unchanged)
                        }
                        (Some(_), Some(_)) => ("amended", &mut outcome.amended),
                    };
                    *counter += 1;
                    let from = next.map_or_else(|| document_id.to_string(), |next| next.id.clone());
                    supersede(from, clause.id.clone(), change)?;
                }
            }
            if !known.is_empty() {
                outcome.added = now
                    .keys()
                    .filter(|citation| !known.contains(**citation))
                    .count();
            }
            Ok(outcome)
        })
    }
}
