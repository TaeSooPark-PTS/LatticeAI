use super::*;

pub(super) fn check_workspace(
    conn: &Connection,
    ws: Option<&str>,
    findings: &mut Vec<IntegrityFinding>,
) -> Result<(), CoreError> {
    if table_exists(conn, "edges") && table_exists(conn, "nodes_v2") {
        let leaks = if let Some(w) = ws {
            collect_string_col_param(
                conn,
                "SELECT e.id FROM edges e
                 JOIN nodes_v2 a ON a.id = e.from_node
                 JOIN nodes_v2 b ON b.id = e.to_node
                 WHERE COALESCE(NULLIF(TRIM(a.workspace_id), ''), 'personal')
                    != COALESCE(NULLIF(TRIM(b.workspace_id), ''), 'personal')
                   AND (COALESCE(NULLIF(TRIM(a.workspace_id), ''), 'personal') = ?1
                     OR COALESCE(NULLIF(TRIM(b.workspace_id), ''), 'personal') = ?1)",
                w,
            )?
        } else {
            collect_string_col(
                conn,
                "SELECT e.id FROM edges e
                 JOIN nodes_v2 a ON a.id = e.from_node
                 JOIN nodes_v2 b ON b.id = e.to_node
                 WHERE COALESCE(NULLIF(TRIM(a.workspace_id), ''), 'personal')
                    != COALESCE(NULLIF(TRIM(b.workspace_id), ''), 'personal')",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::CrossWorkspaceLeak,
            IntegritySeverity::Critical,
            RepairSafety::RequiresApproval,
            leaks,
            "Edges linking nodes that belong to different workspaces.".to_string(),
            "Sever cross-workspace edges after explicit admin review.",
        );
    }

    if table_exists(conn, "nodes") && table_exists(conn, "nodes_v2") {
        let dup_uris = if let Some(w) = ws {
            collect_string_col_param(
                conn,
                "SELECT json_extract(n.metadata_json, '$.source_uri') || ' (x' || COUNT(*) || ')'
                 FROM nodes n
                 LEFT JOIN nodes_v2 v ON v.id = n.id
                 WHERE n.type IN ('Document', 'File')
                   AND COALESCE(v.superseded_by, '') = ''
                   AND COALESCE(json_extract(n.metadata_json, '$.source_uri'), '') != ''
                   AND COALESCE(NULLIF(TRIM(v.workspace_id), ''), 'personal') = ?1
                 GROUP BY COALESCE(NULLIF(TRIM(v.workspace_id), ''), 'personal'),
                          json_extract(n.metadata_json, '$.source_uri')
                 HAVING COUNT(*) > 1",
                w,
            )?
        } else {
            collect_string_col(
                conn,
                "SELECT json_extract(n.metadata_json, '$.source_uri') || ' (x' || COUNT(*) || ')'
                 FROM nodes n
                 LEFT JOIN nodes_v2 v ON v.id = n.id
                 WHERE n.type IN ('Document', 'File')
                   AND COALESCE(v.superseded_by, '') = ''
                   AND COALESCE(json_extract(n.metadata_json, '$.source_uri'), '') != ''
                 GROUP BY COALESCE(NULLIF(TRIM(v.workspace_id), ''), 'personal'),
                          json_extract(n.metadata_json, '$.source_uri')
                 HAVING COUNT(*) > 1",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::DuplicateNaturalKey,
            IntegritySeverity::Warning,
            RepairSafety::RequiresApproval,
            dup_uris,
            "Multiple active Document/File nodes share the same source_uri in a workspace."
                .to_string(),
            "Supersede older duplicate revisions after diff review.",
        );
    }

    if table_exists(conn, "local_file_index") {
        let missing_paths: Vec<String> = if let Some(w) = ws {
            if table_exists(conn, "nodes") {
                let sql = if table_exists(conn, "nodes_v2") {
                    "SELECT f.id, f.file_path, COALESCE(f.graph_node_id, '')
                     FROM local_file_index f
                     JOIN nodes n ON n.id = f.graph_node_id
                     LEFT JOIN nodes_v2 v ON v.id = n.id
                     WHERE f.deleted = 0
                       AND COALESCE(NULLIF(TRIM(v.workspace_id), ''), NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1"
                } else {
                    "SELECT f.id, f.file_path, COALESCE(f.graph_node_id, '')
                     FROM local_file_index f
                     JOIN nodes n ON n.id = f.graph_node_id
                     WHERE f.deleted = 0
                       AND COALESCE(NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1"
                };
                let mut stmt = conn.prepare(sql)?;
                let out = stmt
                    .query_map(params![w], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })?
                    .filter_map(Result::ok)
                    .filter(|(_, path, _)| !path.trim().is_empty() && !Path::new(path).exists())
                    .map(|(id, path, node_id)| format!("{id}:{node_id}:{path}"))
                    .collect();
                out
            } else {
                Vec::new()
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, file_path, COALESCE(graph_node_id, '') FROM local_file_index WHERE deleted = 0",
            )?;
            let out = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .filter_map(Result::ok)
                .filter(|(_, path, _)| !path.trim().is_empty() && !Path::new(path).exists())
                .map(|(id, path, node_id)| format!("{id}:{node_id}:{path}"))
                .collect();
            out
        };
        push_finding(
            findings,
            IntegrityIssueKind::MissingFilePath,
            IntegritySeverity::Warning,
            RepairSafety::RequiresApproval,
            missing_paths,
            "Indexed local file paths no longer exist on disk.".to_string(),
            "Approve pruning of deleted local file records or relocate moved files.",
        );
    }

    if table_exists(conn, "nodes") && table_exists(conn, "nodes_v2") {
        let v2_missing = if let Some(w) = ws {
            collect_string_col_param(
                conn,
                "SELECT n.id FROM nodes n
                 LEFT JOIN nodes_v2 v ON v.id = n.id
                 WHERE v.id IS NULL
                   AND COALESCE(NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1",
                w,
            )?
        } else {
            collect_string_col(
                conn,
                "SELECT n.id FROM nodes n LEFT JOIN nodes_v2 v ON v.id = n.id WHERE v.id IS NULL",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::IndexDriftV2,
            IntegritySeverity::Warning,
            RepairSafety::SafeAuto,
            v2_missing,
            "Nodes present in primary nodes table missing from nodes_v2 projection.".to_string(),
            "Backfill missing nodes_v2 rows from nodes.",
        );
    }
    if table_exists(conn, "nodes") && table_exists(conn, "node_fts") {
        let fts_drift = if let Some(w) = ws {
            if table_exists(conn, "nodes_v2") {
                collect_string_col_param(
                    conn,
                    "SELECT n.id FROM nodes n
                     LEFT JOIN nodes_v2 v ON v.id = n.id
                     LEFT JOIN node_fts f ON f.node_id = n.id
                     WHERE f.node_id IS NULL
                       AND COALESCE(NULLIF(TRIM(v.workspace_id), ''), NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1",
                    w,
                )?
            } else {
                collect_string_col_param(
                    conn,
                    "SELECT n.id FROM nodes n
                     LEFT JOIN node_fts f ON f.node_id = n.id
                     WHERE f.node_id IS NULL
                       AND COALESCE(NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1",
                    w,
                )?
            }
        } else {
            collect_string_col(
                conn,
                "SELECT n.id FROM nodes n
                 LEFT JOIN node_fts f ON f.node_id = n.id
                 WHERE f.node_id IS NULL",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::IndexDriftFts,
            IntegritySeverity::Warning,
            RepairSafety::SafeAuto,
            fts_drift,
            "Nodes missing from node_fts full-text search index.".to_string(),
            "Backfill missing node_fts entries.",
        );
    }
    if table_exists(conn, "nodes") && table_exists(conn, "vector_embeddings") {
        let missing_vecs = if let Some(w) = ws {
            if table_exists(conn, "nodes_v2") {
                collect_string_col_param(
                    conn,
                    "SELECT n.id FROM nodes n
                     LEFT JOIN nodes_v2 nv ON nv.id = n.id
                     LEFT JOIN vector_embeddings v ON v.item_id = n.id
                     WHERE n.type IN ('Document', 'File', 'Chunk', 'Note', 'Fact')
                       AND v.item_id IS NULL
                       AND COALESCE(NULLIF(TRIM(nv.workspace_id), ''), NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1
                       AND LENGTH(TRIM(COALESCE(n.title, '') || COALESCE(n.summary, ''))) > 0",
                    w,
                )?
            } else {
                collect_string_col_param(
                    conn,
                    "SELECT n.id FROM nodes n
                     LEFT JOIN vector_embeddings v ON v.item_id = n.id
                     WHERE n.type IN ('Document', 'File', 'Chunk', 'Note', 'Fact')
                       AND v.item_id IS NULL
                       AND COALESCE(NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1
                       AND LENGTH(TRIM(COALESCE(n.title, '') || COALESCE(n.summary, ''))) > 0",
                    w,
                )?
            }
        } else {
            collect_string_col(
                conn,
                "SELECT n.id FROM nodes n
                 LEFT JOIN vector_embeddings v ON v.item_id = n.id
                 WHERE n.type IN ('Document', 'File', 'Chunk', 'Note', 'Fact')
                   AND v.item_id IS NULL
                   AND LENGTH(TRIM(COALESCE(n.title, '') || COALESCE(n.summary, ''))) > 0",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::IndexDriftVector,
            IntegritySeverity::Info,
            RepairSafety::RequiresApproval,
            missing_vecs,
            "Searchable nodes lacking corresponding vector_embeddings entries.".to_string(),
            "Enqueue background vector indexing for missing nodes.",
        );
    }

    let mut dag_edges: Vec<(String, String, String)> = Vec::new();
    if table_exists(conn, "edges") {
        let type_list = DAG_EDGE_TYPES
            .iter()
            .map(|t| format!("'{t}'"))
            .collect::<Vec<_>>()
            .join(",");
        if let Some(w) = ws {
            let sql = if table_exists(conn, "nodes_v2") {
                format!(
                    "SELECT e.id, e.from_node, e.to_node FROM edges e
                     JOIN nodes n1 ON n1.id = e.from_node
                     LEFT JOIN nodes_v2 v1 ON v1.id = n1.id
                     JOIN nodes n2 ON n2.id = e.to_node
                     LEFT JOIN nodes_v2 v2 ON v2.id = n2.id
                     WHERE UPPER(e.type) IN ({type_list})
                       AND COALESCE(NULLIF(TRIM(v1.workspace_id), ''), NULLIF(TRIM(json_extract(n1.metadata_json, '$.workspace_id')), ''), 'personal') = ?1
                       AND COALESCE(NULLIF(TRIM(v2.workspace_id), ''), NULLIF(TRIM(json_extract(n2.metadata_json, '$.workspace_id')), ''), 'personal') = ?1"
                )
            } else {
                format!(
                    "SELECT e.id, e.from_node, e.to_node FROM edges e
                     JOIN nodes n1 ON n1.id = e.from_node
                     JOIN nodes n2 ON n2.id = e.to_node
                     WHERE UPPER(e.type) IN ({type_list})
                       AND COALESCE(NULLIF(TRIM(json_extract(n1.metadata_json, '$.workspace_id')), ''), 'personal') = ?1
                       AND COALESCE(NULLIF(TRIM(json_extract(n2.metadata_json, '$.workspace_id')), ''), 'personal') = ?1"
                )
            };
            let mut stmt = conn.prepare(&sql)?;
            for row in stmt
                .query_map(params![w], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .filter_map(Result::ok)
            {
                dag_edges.push(row);
            }
        } else {
            let mut stmt = conn.prepare(&format!(
                "SELECT id, from_node, to_node FROM edges WHERE UPPER(type) IN ({type_list})"
            ))?;
            for row in stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .filter_map(Result::ok)
            {
                dag_edges.push(row);
            }
        }
    }
    if table_exists(conn, "nodes_v2") {
        if let Some(w) = ws {
            let mut stmt = conn.prepare(
                "SELECT 'superseded_by:' || id, id, superseded_by
                 FROM nodes_v2
                 WHERE superseded_by IS NOT NULL AND TRIM(superseded_by) != ''
                   AND COALESCE(NULLIF(TRIM(workspace_id), ''), 'personal') = ?1",
            )?;
            for row in stmt
                .query_map(params![w], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .filter_map(Result::ok)
            {
                dag_edges.push(row);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT 'superseded_by:' || id, id, superseded_by
                 FROM nodes_v2
                 WHERE superseded_by IS NOT NULL AND TRIM(superseded_by) != ''",
            )?;
            for row in stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })?
                .filter_map(Result::ok)
            {
                dag_edges.push(row);
            }
        }
    }
    let cyclic_ids = detect_cycles(&dag_edges);
    push_finding(
        findings,
        IntegrityIssueKind::CyclicRelationship,
        IntegritySeverity::Critical,
        RepairSafety::RequiresApproval,
        cyclic_ids,
        "Cycle detected in DAG-invariant relationships (SUPERSEDES/PART_OF/DEPENDS_ON/VERSION_OF/DERIVED_FROM)."
            .to_string(),
        "Break cycle edges after manual inspection.",
    );

    Ok(())
}
