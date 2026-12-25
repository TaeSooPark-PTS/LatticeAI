use super::separation::table_exists;
use super::*;

struct Layer {
    name: &'static str,
    from: &'static str,
    to: &'static str,
    nodes: &'static str,
    identity: &'static [&'static str],
}

const LAYERS: [Layer; 2] = [
    Layer {
        name: "edges",
        from: "from_node",
        to: "to_node",
        nodes: "nodes",
        identity: &["type"],
    },
    Layer {
        name: "edges_v2",
        from: "source",
        to: "target",
        nodes: "nodes_v2",
        identity: &["type", "legacy_type"],
    },
];

fn swapped<'a>(id: &'a str, old: &str, new: &'a str) -> &'a str {
    if id == old {
        new
    } else {
        id
    }
}

/// Moves the relationships of `duplicate` to `canonical` in both edge tables. A relationship the
/// canonical entity already has, and one between the two, stays where it is.
pub(super) fn move_edges(
    tx: &Connection,
    duplicate: &str,
    canonical: &str,
) -> Result<Vec<MigratedEdgeSnapshot>, CoreError> {
    let mut moved = Vec::new();
    for layer in &LAYERS {
        let Layer {
            name,
            from,
            to,
            nodes,
            ..
        } = layer;
        if !table_exists(tx, name)? {
            continue;
        }
        let known: bool = tx.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM {nodes} WHERE id = ?1)"),
            params![canonical],
            |row| row.get(0),
        )?;
        if !known {
            continue;
        }
        let incident: Vec<(String, String, String)> = tx
            .prepare(&format!(
                "SELECT id, {from}, {to} FROM {name}
                 WHERE UPPER(type) != 'SAME_AS' AND ({from} = ?1 OR {to} = ?1) ORDER BY id"
            ))?
            .query_map(params![duplicate], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        for (edge_id, original_from, original_to) in incident {
            let new_from = swapped(&original_from, duplicate, canonical);
            let new_to = swapped(&original_to, duplicate, canonical);
            if new_from == new_to {
                continue;
            }
            let changed = tx.execute(
                &format!("UPDATE OR IGNORE {name} SET {from} = ?1, {to} = ?2 WHERE id = ?3"),
                params![new_from, new_to, edge_id],
            )?;
            if changed > 0 {
                moved.push(MigratedEdgeSnapshot {
                    edge_id,
                    original_from,
                    original_to,
                    layer: (*name).to_string(),
                });
            }
        }
    }
    Ok(moved)
}

/// Gives every moved relationship its own ends back. One that was written anew in the meantime
/// keeps the newer row, and a deleted one stays deleted.
pub(super) fn restore_edges(
    tx: &Connection,
    moved: &[MigratedEdgeSnapshot],
    duplicate: &str,
    canonical: &str,
) -> Result<(), CoreError> {
    for snapshot in moved {
        let Some(layer) = LAYERS.iter().find(|layer| layer.name == snapshot.layer) else {
            continue;
        };
        let Layer { name, from, to, .. } = layer;
        let now_from = swapped(&snapshot.original_from, duplicate, canonical);
        let now_to = swapped(&snapshot.original_to, duplicate, canonical);
        let restored = tx.execute(
            &format!(
                "UPDATE OR IGNORE {name} SET {from} = ?1, {to} = ?2
                 WHERE id = ?3 AND {from} = ?4 AND {to} = ?5"
            ),
            params![
                snapshot.original_from,
                snapshot.original_to,
                snapshot.edge_id,
                now_from,
                now_to
            ],
        )?;
        if restored > 0 {
            continue;
        }
        let same = layer
            .identity
            .iter()
            .map(|column| format!("newer.{column} = {name}.{column}"))
            .collect::<Vec<_>>()
            .join(" AND ");
        tx.execute(
            &format!(
                "DELETE FROM {name} WHERE id = ?3 AND {from} = ?4 AND {to} = ?5
                 AND EXISTS(SELECT 1 FROM {name} newer
                            WHERE newer.{from} = ?1 AND newer.{to} = ?2 AND {same})"
            ),
            params![
                snapshot.original_from,
                snapshot.original_to,
                snapshot.edge_id,
                now_from,
                now_to
            ],
        )?;
    }
    Ok(())
}

/// The SAME_AS link that stood between the two before the merge.
#[derive(Debug, Serialize, Deserialize)]
struct EarlierLink {
    weight: f64,
    metadata_json: String,
}

/// Links the duplicate to the canonical entity and returns the link that was there before.
pub(super) fn link_same(
    tx: &Connection,
    duplicate: &str,
    canonical: &str,
    metadata: &Value,
    now: &str,
) -> Result<Option<String>, CoreError> {
    let earlier = tx
        .query_row(
            "SELECT weight, metadata_json FROM edges
             WHERE from_node = ?1 AND to_node = ?2 AND type = 'SAME_AS'",
            params![duplicate, canonical],
            |row| {
                Ok(EarlierLink {
                    weight: row.get(0)?,
                    metadata_json: row.get(1)?,
                })
            },
        )
        .optional()?;
    tx.execute(
        "INSERT INTO edges(id, from_node, to_node, type, weight, metadata_json, created_at)
         VALUES (?1, ?2, ?3, 'SAME_AS', 1.0, ?4, ?5)
         ON CONFLICT(from_node, to_node, type) DO UPDATE SET metadata_json = excluded.metadata_json",
        params![
            format!("er_same_as:{duplicate}->{canonical}"),
            duplicate,
            canonical,
            metadata.to_string(),
            now
        ],
    )?;
    earlier
        .map(|link| serde_json::to_string(&link))
        .transpose()
        .map_err(|error| CoreError::Runtime(error.to_string()))
}

/// Removes the link of a merge, or puts back the one it replaced.
pub(super) fn unlink_same(
    tx: &Connection,
    duplicate: &str,
    canonical: &str,
    earlier: Option<&str>,
) -> Result<(), CoreError> {
    let earlier: Option<EarlierLink> = earlier
        .map(serde_json::from_str)
        .transpose()
        .map_err(|error| CoreError::Runtime(error.to_string()))?;
    match earlier {
        Some(link) => tx.execute(
            "UPDATE edges SET weight = ?3, metadata_json = ?4
             WHERE from_node = ?1 AND to_node = ?2 AND type = 'SAME_AS'",
            params![duplicate, canonical, link.weight, link.metadata_json],
        )?,
        None => tx.execute(
            "DELETE FROM edges WHERE from_node = ?1 AND to_node = ?2 AND type = 'SAME_AS'",
            params![duplicate, canonical],
        )?,
    };
    Ok(())
}
