use super::GraphWriter;
use lattice_base::store::CoreError;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde_json::{json, Value};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Partition {
    pub owner: String,
    pub workspace: String,
}

pub struct ExportRecord<'a> {
    pub id: &'a str,
    pub format: &'a str,
    pub snapshot_id: &'a str,
    pub layout_version: u32,
    pub request_sha256: &'a str,
    pub key: Option<&'a str>,
    pub token_hash: Option<&'a str>,
    pub nodes: usize,
    pub edges: usize,
    pub engine_version: &'a str,
}

pub enum Transition<'a> {
    Approve,
    Start,
    Complete {
        path: &'a str,
        bytes: usize,
        sha256: &'a str,
        report: Option<String>,
    },
    Fail(&'a str),
    Cancel,
    Expire,
}

fn bookmark(r: &Row<'_>) -> rusqlite::Result<Value> {
    let parse = |i: usize| -> rusqlite::Result<Value> {
        Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or_default())
    };
    Ok(json!({
        "id":r.get::<_,String>(0)?,
        "name":r.get::<_,String>(1)?,
        "scope":parse(2)?,
        "camera":parse(3)?,
        "focus_node_ids":parse(4)?,
        "filters":parse(5)?,
        "snapshot_id":r.get::<_,Option<String>>(6)?,
        "layout_version":r.get::<_,u32>(7)?,
        "created_at":r.get::<_,String>(8)?,
        "updated_at":r.get::<_,String>(9)?
    }))
}

const BOOKMARK: &str = "SELECT id,name,scope,camera_json,focus_node_ids_json,filters_json,
    snapshot_id,layout_version,created_at,updated_at FROM spatial_bookmarks
    WHERE owner=?1 AND workspace=?2 AND deleted_at IS NULL";
const JOB: &str = "SELECT id AS job_id,format,engine,snapshot_id,layout_version,status,progress,
    node_count,edge_count,artifact_bytes AS bytes,artifact_sha256 AS sha256,engine_version,
    created_at,started_at,finished_at,expires_at,error_json,request_sha256,approval_token_hash
    FROM spatial_export_jobs WHERE owner=?1 AND workspace=?2";
const SAVE: &str = "INSERT INTO spatial_bookmarks(
    id,owner,workspace,name,scope,camera_json,focus_node_ids_json,filters_json,snapshot_id,
    layout_version,created_at,updated_at)
    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,?10)
    ON CONFLICT(id) DO UPDATE SET name=excluded.name,scope=excluded.scope,
    camera_json=excluded.camera_json,focus_node_ids_json=excluded.focus_node_ids_json,
    filters_json=excluded.filters_json,snapshot_id=excluded.snapshot_id,updated_at=excluded.updated_at
    WHERE owner=?2 AND workspace=?3 AND deleted_at IS NULL";
const RECORD: &str = "INSERT INTO spatial_export_jobs(
    id,owner,workspace,format,engine,snapshot_id,layout_version,request_sha256,idempotency_key,
    status,approval_token_hash,node_count,edge_count,created_at,engine_version)
    VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
    ON CONFLICT(owner,idempotency_key) WHERE idempotency_key IS NOT NULL DO NOTHING";

fn job(r: &Row<'_>) -> rusqlite::Result<Value> {
    let mut value = json!({});
    for name in r.as_ref().column_names() {
        value[name] = crate::read::column_json(r, name)?;
    }
    Ok(value)
}

impl GraphWriter {
    pub fn list_spatial_bookmarks(&self, p: &Partition) -> Result<Vec<Value>, CoreError> {
        self.store.with_read_conn(|c| {
            let mut q = c.prepare(&format!("{BOOKMARK} ORDER BY updated_at DESC,id"))?;
            let rows = q.query_map(params![p.owner, p.workspace], bookmark)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
    pub fn upsert_spatial_bookmark(
        &self,
        p: &Partition,
        id: &str,
        data: &Value,
    ) -> Result<Value, CoreError> {
        self.save_bookmark(p, id, data, false)
    }
    pub fn patch_spatial_bookmark(
        &self,
        p: &Partition,
        id: &str,
        data: &Value,
    ) -> Result<Value, CoreError> {
        self.save_bookmark(p, id, data, true)
    }
    fn save_bookmark(
        &self,
        p: &Partition,
        id: &str,
        data: &Value,
        patch: bool,
    ) -> Result<Value, CoreError> {
        let now = self.clock.now_iso();
        self.write_txn(|tx| {
            let sql = format!("{BOOKMARK} AND id=?3");
            let load = || {
                tx.query_row(&sql, params![p.owner, p.workspace, id], bookmark)
                    .optional()
            };
            let mut v = match load()? {
                Some(v) => v,
                None if patch => return Ok(Value::Null),
                None => json!({
                    "scope":"workspace", "camera":{}, "focus_node_ids":[],
                    "filters":{}, "layout_version":1
                }),
            };
            let invalid = || CoreError::InvalidRequest("invalid bookmark".into());
            for (k, val) in data.as_object().ok_or_else(invalid)? {
                v[k] = val.clone();
            }
            let name = v["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or_else(invalid)?;
            let focus = v["focus_node_ids"].as_array().ok_or_else(invalid)?;
            if !v["scope"].is_string()
                || (!v["snapshot_id"].is_null() && !v["snapshot_id"].is_string())
                || !v["camera"].is_object()
                || !v["filters"].is_object()
                || focus.len() > 500
                || !focus.iter().all(Value::is_string)
                || v["layout_version"] != 1
            {
                return Err(invalid());
            }
            tx.execute(
                SAVE,
                params![
                    id,
                    p.owner,
                    p.workspace,
                    name,
                    v["scope"].to_string(),
                    v["camera"].to_string(),
                    v["focus_node_ids"].to_string(),
                    v["filters"].to_string(),
                    v["snapshot_id"].as_str(),
                    now
                ],
            )?;
            Ok(load()?.unwrap_or_default())
        })
    }

    pub fn soft_delete_spatial_bookmark(&self, p: &Partition, id: &str) -> Result<bool, CoreError> {
        let sql = "UPDATE spatial_bookmarks SET deleted_at=?4,updated_at=?4
            WHERE owner=?1 AND workspace=?2 AND id=?3 AND deleted_at IS NULL";
        self.write_txn(|tx| {
            Ok(tx.execute(sql, params![p.owner, p.workspace, id, self.clock.now_iso()])? == 1)
        })
    }

    pub fn record_spatial_export(
        &self,
        p: &Partition,
        r: &ExportRecord<'_>,
    ) -> Result<bool, CoreError> {
        let engine = if r.format == "glb" {
            "native"
        } else {
            "blender"
        };
        let status = if r.token_hash.is_some() {
            "waiting_approval"
        } else {
            "queued"
        };
        self.write_txn(|tx| {
            let count = tx.execute(
                RECORD,
                params![
                    r.id,
                    p.owner,
                    p.workspace,
                    r.format,
                    engine,
                    r.snapshot_id,
                    r.layout_version,
                    r.request_sha256,
                    r.key,
                    status,
                    r.token_hash,
                    r.nodes as i64,
                    r.edges as i64,
                    self.clock.now_iso(),
                    r.engine_version
                ],
            )?;
            Ok(count == 1)
        })
    }
    pub fn get_spatial_export(&self, p: &Partition, id: &str) -> Result<Option<Value>, CoreError> {
        self.lookup_export(p, "id", id)
    }
    pub fn spatial_export_by_key(
        &self,
        p: &Partition,
        key: &str,
    ) -> Result<Option<Value>, CoreError> {
        self.lookup_export(p, "idempotency_key", key)
    }
    fn lookup_export(
        &self,
        p: &Partition,
        column: &str,
        val: &str,
    ) -> Result<Option<Value>, CoreError> {
        self.store.with_read_conn(|c| {
            Ok(c.query_row(
                &format!("{JOB} AND {column}=?3"),
                params![p.owner, p.workspace, val],
                job,
            )
            .optional()?)
        })
    }
    pub fn list_spatial_exports(&self, p: &Partition) -> Result<Vec<Value>, CoreError> {
        self.store.with_read_conn(|c| {
            let mut q = c.prepare(&format!("{JOB} ORDER BY created_at DESC,id"))?;
            let rows = q.query_map(params![p.owner, p.workspace], job)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
    pub fn transition_spatial_export(
        &self,
        p: &Partition,
        id: &str,
        event: Transition<'_>,
    ) -> Result<bool, CoreError> {
        let (status, allowed, progress) = match &event {
            Transition::Approve => ("queued", "'waiting_approval'", 0),
            Transition::Start => ("running", "'queued'", 10),
            Transition::Complete { .. } => ("completed", "'running'", 100),
            Transition::Fail(_) => ("failed", "'running','queued','waiting_approval'", 0),
            Transition::Cancel => (
                "cancelled",
                "'waiting_approval','queued','running','completed','failed','expired'",
                0,
            ),
            Transition::Expire => ("expired", "'completed'", 0),
        };
        let (path, size, hash, report) = match &event {
            Transition::Complete {
                path,
                bytes,
                sha256,
                report,
            } => (
                Some(path),
                Some(*bytes as i64),
                Some(sha256),
                report.as_ref(),
            ),
            _ => (None, None, None, None),
        };
        let error = if let Transition::Fail(reason) = &event {
            Some(json!({"code":reason}).to_string())
        } else {
            None
        };
        let sql = format!(
            "UPDATE spatial_export_jobs SET status=?4,progress=?5,
            approval_token_hash=NULL,artifact_relpath=?6,artifact_bytes=?7,artifact_sha256=?8,
            sandbox_report_json=?9,error_json=?10,
            started_at=CASE WHEN ?4='running' THEN ?11 ELSE started_at END,
            finished_at=CASE WHEN ?4 IN ('queued','running') THEN NULL ELSE ?11 END
            WHERE owner=?1 AND workspace=?2 AND id=?3 AND status IN ({allowed})"
        );
        self.write_txn(|tx| {
            let count = tx.execute(
                &sql,
                params![
                    p.owner,
                    p.workspace,
                    id,
                    status,
                    progress,
                    path,
                    size,
                    hash,
                    report,
                    error,
                    self.clock.now_iso()
                ],
            )?;
            Ok(count == 1)
        })
    }

    pub fn reset_interrupted_spatial_exports(&self) -> Result<usize, CoreError> {
        let sql = "UPDATE spatial_export_jobs SET status='failed',approval_token_hash=NULL,
            finished_at=?,error_json='{\"code\":\"interrupted\"}'
            WHERE status IN ('running','queued','waiting_approval')";
        self.write_txn(|tx| Ok(tx.execute(sql, [self.clock.now_iso()])?))
    }

    pub fn restore_spatial_exports(conn: &mut Connection, dir: &Path) -> Result<(), CoreError> {
        let tx = conn.transaction()?;
        super::outbox::regenerate_lineage(&tx)?;
        if !tx.table_exists(None, "spatial_export_jobs")? {
            tx.commit()?;
            return Ok(());
        }
        let mut q =
            tx.prepare("SELECT id,format FROM spatial_export_jobs WHERE status='completed'")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (id, format) = row?;
            if id.len() != 32
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || !matches!(format.as_str(), "glb" | "blend")
                || !dir
                    .join("spatial_exports")
                    .join(&id)
                    .join(format!("graph.{format}"))
                    .is_file()
            {
                tx.execute(
                    "UPDATE spatial_export_jobs SET status='expired' WHERE id=?",
                    [id],
                )?;
            }
        }
        drop(q);
        tx.execute("UPDATE spatial_export_jobs SET status='expired',approval_token_hash=NULL WHERE status IN ('waiting_approval','queued','running')",[])?;
        tx.commit()?;
        Ok(())
    }
}
