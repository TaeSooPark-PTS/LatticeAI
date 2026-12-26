use super::*;

pub(super) fn check_storage(
    conn: &Connection,
    ws: Option<&str>,
    findings: &mut Vec<IntegrityFinding>,
) -> Result<(bool, usize), CoreError> {
    let integrity_rows = collect_string_col(conn, "PRAGMA integrity_check")?;
    let sqlite_integrity_ok =
        integrity_rows.len() == 1 && integrity_rows[0].eq_ignore_ascii_case("ok");
    if !sqlite_integrity_ok {
        push_finding(
            findings,
            IntegrityIssueKind::SqliteCorruption,
            IntegritySeverity::Critical,
            RepairSafety::RequiresApproval,
            integrity_rows,
            "SQLite PRAGMA integrity_check reported B-tree or page errors.".to_string(),
            "Restore from the latest verified backup snapshot.",
        );
    }

    let foreign_key_violations = if ws.is_none() {
        let fk_violations: Vec<String> = {
            let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
            let out = stmt
                .query_map([], |r| {
                    let tbl: String = r.get(0)?;
                    let rowid: i64 = r.get(1)?;
                    let parent: String = r.get(2)?;
                    Ok(format!("{tbl}:{rowid}->{parent}"))
                })?
                .filter_map(Result::ok)
                .collect();
            out
        };
        let count = fk_violations.len();
        push_finding(
            findings,
            IntegrityIssueKind::ForeignKeyViolation,
            IntegritySeverity::Critical,
            RepairSafety::SafeAuto,
            fk_violations,
            "Rows failed SQLite PRAGMA foreign_key_check.".to_string(),
            "Remove dangling child rows after snapshot backup.",
        );
        count
    } else {
        0
    };

    if table_exists(conn, "edges") && table_exists(conn, "nodes") {
        let dangling = if let Some(w) = ws {
            if table_exists(conn, "nodes_v2") {
                collect_string_col_param(
                    conn,
                    "SELECT e.id FROM edges e
                     LEFT JOIN nodes n1 ON n1.id = e.from_node
                     LEFT JOIN nodes_v2 v1 ON v1.id = n1.id
                     LEFT JOIN nodes n2 ON n2.id = e.to_node
                     LEFT JOIN nodes_v2 v2 ON v2.id = n2.id
                     WHERE (n1.id IS NULL AND n2.id IS NOT NULL
                            AND COALESCE(NULLIF(TRIM(v2.workspace_id), ''), NULLIF(TRIM(json_extract(n2.metadata_json, '$.workspace_id')), ''), 'personal') = ?1)
                        OR (n2.id IS NULL AND n1.id IS NOT NULL
                            AND COALESCE(NULLIF(TRIM(v1.workspace_id), ''), NULLIF(TRIM(json_extract(n1.metadata_json, '$.workspace_id')), ''), 'personal') = ?1)",
                    w,
                )?
            } else {
                collect_string_col_param(
                    conn,
                    "SELECT e.id FROM edges e
                     LEFT JOIN nodes n1 ON n1.id = e.from_node
                     LEFT JOIN nodes n2 ON n2.id = e.to_node
                     WHERE (n1.id IS NULL AND n2.id IS NOT NULL
                            AND COALESCE(NULLIF(TRIM(json_extract(n2.metadata_json, '$.workspace_id')), ''), 'personal') = ?1)
                        OR (n2.id IS NULL AND n1.id IS NOT NULL
                            AND COALESCE(NULLIF(TRIM(json_extract(n1.metadata_json, '$.workspace_id')), ''), 'personal') = ?1)",
                    w,
                )?
            }
        } else {
            collect_string_col(
                conn,
                "SELECT e.id FROM edges e
                 LEFT JOIN nodes n1 ON n1.id = e.from_node
                 LEFT JOIN nodes n2 ON n2.id = e.to_node
                 WHERE n1.id IS NULL OR n2.id IS NULL",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::DanglingEdge,
            IntegritySeverity::Critical,
            RepairSafety::SafeAuto,
            dangling,
            "Edges referencing non-existent source or target nodes.".to_string(),
            "Delete dangling rows from edges.",
        );
    }
    if table_exists(conn, "edges_v2") && table_exists(conn, "nodes_v2") {
        let dangling_v2 = if let Some(w) = ws {
            collect_string_col_param(
                conn,
                "SELECT e.id FROM edges_v2 e
                 LEFT JOIN nodes_v2 n1 ON n1.id = e.source
                 LEFT JOIN nodes_v2 n2 ON n2.id = e.target
                 WHERE (n1.id IS NULL AND n2.id IS NOT NULL
                        AND COALESCE(NULLIF(TRIM(n2.workspace_id), ''), 'personal') = ?1)
                    OR (n2.id IS NULL AND n1.id IS NOT NULL
                        AND COALESCE(NULLIF(TRIM(n1.workspace_id), ''), 'personal') = ?1)",
                w,
            )?
        } else {
            collect_string_col(
                conn,
                "SELECT e.id FROM edges_v2 e
                 LEFT JOIN nodes_v2 n1 ON n1.id = e.source
                 LEFT JOIN nodes_v2 n2 ON n2.id = e.target
                 WHERE n1.id IS NULL OR n2.id IS NULL",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::DanglingEdgeV2,
            IntegritySeverity::Critical,
            RepairSafety::SafeAuto,
            dangling_v2,
            "edges_v2 rows referencing missing nodes_v2 endpoints.".to_string(),
            "Delete dangling rows from edges_v2.",
        );
    }
    if ws.is_none() && table_exists(conn, "edge_occurrences") && table_exists(conn, "edges_v2") {
        let dangling_occ = collect_string_col(
            conn,
            "SELECT CAST(o.id AS TEXT) FROM edge_occurrences o
             LEFT JOIN edges_v2 e ON e.id = o.edge_id
             WHERE e.id IS NULL",
        )?;
        push_finding(
            findings,
            IntegrityIssueKind::DanglingEdgeOccurrence,
            IntegritySeverity::Warning,
            RepairSafety::SafeAuto,
            dangling_occ,
            "edge_occurrences rows detached from any parent edge.".to_string(),
            "Delete orphaned edge_occurrences rows.",
        );
    }

    if table_exists(conn, "chunks") && table_exists(conn, "nodes") {
        let orphan_chunks = if let Some(w) = ws {
            collect_string_col_param(
                conn,
                "SELECT c.id FROM chunks c
                 LEFT JOIN nodes n ON n.id = c.source_node
                 WHERE (c.source_node IS NULL OR c.source_node = '' OR n.id IS NULL)
                   AND COALESCE(NULLIF(TRIM(json_extract(c.metadata_json, '$.workspace_id')), ''), 'personal') = ?1",
                w,
            )?
        } else {
            collect_string_col(
                conn,
                "SELECT c.id FROM chunks c
                 LEFT JOIN nodes n ON n.id = c.source_node
                 WHERE c.source_node IS NULL OR c.source_node = '' OR n.id IS NULL",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::OrphanChunk,
            IntegritySeverity::Critical,
            RepairSafety::SafeAuto,
            orphan_chunks,
            "Chunks detached from a valid parent document/source node.".to_string(),
            "Delete orphan chunk rows and cascade their vector entries.",
        );
    }
    if table_exists(conn, "vector_embeddings") && table_exists(conn, "nodes") {
        let has_chunks = table_exists(conn, "chunks");
        let orphan_vecs = if let Some(w) = ws {
            let sql = if has_chunks {
                "SELECT v.item_id FROM vector_embeddings v
                 LEFT JOIN nodes n ON n.id = v.item_id
                 LEFT JOIN chunks c ON c.id = v.item_id
                 WHERE n.id IS NULL AND c.id IS NULL
                   AND COALESCE(NULLIF(TRIM(json_extract(v.metadata_json, '$.workspace_id')), ''), 'personal') = ?1"
            } else {
                "SELECT v.item_id FROM vector_embeddings v
                 LEFT JOIN nodes n ON n.id = v.item_id
                 WHERE n.id IS NULL
                   AND COALESCE(NULLIF(TRIM(json_extract(v.metadata_json, '$.workspace_id')), ''), 'personal') = ?1"
            };
            collect_string_col_param(conn, sql, w)?
        } else {
            let sql = if has_chunks {
                "SELECT v.item_id FROM vector_embeddings v
                 LEFT JOIN nodes n ON n.id = v.item_id
                 LEFT JOIN chunks c ON c.id = v.item_id
                 WHERE n.id IS NULL AND c.id IS NULL"
            } else {
                "SELECT v.item_id FROM vector_embeddings v
                 LEFT JOIN nodes n ON n.id = v.item_id
                 WHERE n.id IS NULL"
            };
            collect_string_col(conn, sql)?
        };
        push_finding(
            findings,
            IntegrityIssueKind::OrphanVector,
            IntegritySeverity::Warning,
            RepairSafety::SafeAuto,
            orphan_vecs,
            "Vector embeddings whose parent node/chunk no longer exists.".to_string(),
            "Delete orphaned vector_embeddings rows.",
        );
    }
    if table_exists(conn, "ingestion_provenance") && table_exists(conn, "nodes") {
        let orphan_prov = if let Some(w) = ws {
            collect_string_col_param(
                conn,
                "SELECT CAST(p.id AS TEXT) FROM ingestion_provenance p
                 LEFT JOIN nodes n ON n.id = p.node_id
                 WHERE n.id IS NULL
                   AND COALESCE(NULLIF(TRIM(p.workspace_id), ''), 'personal') = ?1",
                w,
            )?
        } else {
            collect_string_col(
                conn,
                "SELECT CAST(p.id AS TEXT) FROM ingestion_provenance p
                 LEFT JOIN nodes n ON n.id = p.node_id
                 WHERE n.id IS NULL",
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::OrphanProvenance,
            IntegritySeverity::Warning,
            RepairSafety::SafeAuto,
            orphan_prov,
            "ingestion_provenance records referencing deleted nodes.".to_string(),
            "Delete orphaned ingestion_provenance rows.",
        );

        let placeholders = PROVENANCE_REQUIRED_TYPES
            .iter()
            .map(|t| format!("'{t}'"))
            .collect::<Vec<_>>()
            .join(",");
        let missing_prov = if let Some(w) = ws {
            let sql = if table_exists(conn, "nodes_v2") {
                format!(
                    "SELECT n.id FROM nodes n
                     LEFT JOIN nodes_v2 v ON v.id = n.id
                     LEFT JOIN ingestion_provenance p ON p.node_id = n.id
                     WHERE n.type IN ({placeholders})
                       AND p.node_id IS NULL
                       AND COALESCE(NULLIF(TRIM(v.workspace_id), ''), NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1
                       AND COALESCE(json_extract(n.metadata_json, '$.source_uri'), '') = ''
                       AND COALESCE(json_extract(n.metadata_json, '$.source_path'), '') = ''
                       AND COALESCE(json_extract(n.metadata_json, '$.provenance_source'), '') = ''"
                )
            } else {
                format!(
                    "SELECT n.id FROM nodes n
                     LEFT JOIN ingestion_provenance p ON p.node_id = n.id
                     WHERE n.type IN ({placeholders})
                       AND p.node_id IS NULL
                       AND COALESCE(NULLIF(TRIM(json_extract(n.metadata_json, '$.workspace_id')), ''), 'personal') = ?1
                       AND COALESCE(json_extract(n.metadata_json, '$.source_uri'), '') = ''
                       AND COALESCE(json_extract(n.metadata_json, '$.source_path'), '') = ''
                       AND COALESCE(json_extract(n.metadata_json, '$.provenance_source'), '') = ''"
                )
            };
            collect_string_col_param(conn, &sql, w)?
        } else {
            collect_string_col(
                conn,
                &format!(
                    "SELECT n.id FROM nodes n
                     LEFT JOIN ingestion_provenance p ON p.node_id = n.id
                     WHERE n.type IN ({placeholders})
                       AND p.node_id IS NULL
                       AND COALESCE(json_extract(n.metadata_json, '$.source_uri'), '') = ''
                       AND COALESCE(json_extract(n.metadata_json, '$.source_path'), '') = ''
                       AND COALESCE(json_extract(n.metadata_json, '$.provenance_source'), '') = ''"
                ),
            )?
        };
        push_finding(
            findings,
            IntegrityIssueKind::MissingProvenance,
            IntegritySeverity::Warning,
            RepairSafety::RequiresApproval,
            missing_prov,
            "Core Document/File/Fact/Decision nodes lacking provenance metadata or ingestion_provenance row."
                .to_string(),
            "Attach provenance source metadata or quarantine ungrounded nodes.",
        );
    }

    Ok((sqlite_integrity_ok, foreign_key_violations))
}
