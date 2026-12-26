use super::*;
use axum::{
    body::Body,
    http::{header, HeaderMap},
};
use blender::Bridge;
use lattice_render::spatial::glb::{encode_spatial_glb, GlbNode, GlbSceneInput};
use lattice_retrieval::knowledge_graph_api::graph_view_with_layout;
use lattice_search::graph_layout::{scene::SpatialScene, LayoutCache, LayoutDim, LAYOUT_VERSION};
use std::{collections::HashMap, fs, io::Write};

#[derive(Deserialize, serde::Serialize)]
pub(super) struct Request {
    snapshot_id: String,
    format: String,
    scope: Option<String>,
    limit: Option<i64>,
    #[serde(default)]
    include_superseded: bool,
}

fn scene_input(scene: SpatialScene, include: bool) -> GlbSceneInput {
    let mut input = GlbSceneInput::default();
    let mut indices = HashMap::new();
    for n in scene.nodes.into_iter().filter(|n| include || !n.superseded) {
        let pos = n.position3d;
        indices.insert(n.id.clone(), input.nodes.len());
        input.nodes.push(GlbNode {
            id: n.id,
            kind: n.kind,
            community_id: n.community_id,
            translation: [pos.x as f32, pos.y as f32, pos.z as f32],
            scale: 3.,
        });
    }
    input.edges = scene
        .edges
        .into_iter()
        .filter(|e| include || !e.superseded)
        .filter_map(|e| Some([*indices.get(&e.from)?, *indices.get(&e.to)?]))
        .collect();
    input
}

impl Access {
    fn job(&self, id: &str) -> Api<Value> {
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(MISSING);
        }
        self.graph
            .get_spatial_export(&self.partition, id)?
            .ok_or(MISSING)
    }
    fn transition(&self, id: &str, t: Transition<'_>) -> Api<()> {
        if self
            .graph
            .transition_spatial_export(&self.partition, id, t)?
        {
            Ok(())
        } else {
            Err(CONFLICT)
        }
    }
    async fn scene(&self, r: &Request) -> Api<GlbSceneInput> {
        let mut scope = self.scope.clone();
        if let Some(s) = r
            .scope
            .as_deref()
            .filter(|s| !matches!(*s, "workspace" | "all"))
        {
            if s.trim().is_empty()
                || lattice_graph_store::viewer_scope::is_viewer_entry(s)
                || scope
                    .allowed_workspaces
                    .as_ref()
                    .is_some_and(|set| !set.contains(s))
                || (!self.partition.workspace.starts_with("all:") && self.partition.workspace != s)
            {
                return Err(DENIED);
            }
            scope.allowed_workspaces = lattice_graph_store::workspace_scope(
                Some(s),
                lattice_graph_store::viewer_scope::scope_viewer(scope.allowed_workspaces.as_ref()),
            );
        }
        let limit = r.limit.unwrap_or(300);
        let value = self
            .graph
            .store()
            .read(move |conn| {
                graph_view_with_layout(
                    conn,
                    limit,
                    &scope,
                    0.,
                    Some(&LayoutCache::default()),
                    LayoutDim::Spatial,
                )
            })
            .await?;
        let scene: SpatialScene = serde_json::from_value(value).map_err(|_| INTERNAL)?;
        if scene.snapshot_id != r.snapshot_id {
            return Err(Failure(Code::CONFLICT, "snapshot_stale"));
        }
        Ok(scene_input(scene, r.include_superseded))
    }
    fn location(&self, id: &str, format: &str) -> Api<PathBuf> {
        if !matches!(format, "glb" | "blend") {
            return Err(BAD);
        }
        let root = self.dir.join("spatial_exports");
        let folder = root.join(id);
        if root.is_symlink() || folder.is_symlink() {
            return Err(DENIED);
        }
        Ok(folder.join(format!("graph.{format}")))
    }
    fn finish(&self, id: &str, format: &str, bytes: &[u8], report: Option<String>) -> Api<()> {
        if bytes.len() as u64 > LIMIT {
            return Err(INTERNAL);
        }
        let path = self.location(id, format)?;
        let parent = path.parent().ok_or(INTERNAL)?;
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        temp.write_all(&lattice_vault::files::to_store(&path, bytes)?)?;
        temp.persist_noclobber(&path).map_err(|_| INTERNAL)?;
        let result = self.transition(
            id,
            Transition::Complete {
                path: &format!("spatial_exports/{id}/graph.{format}"),
                bytes: bytes.len(),
                sha256: &sha256_bytes(bytes),
                report,
            },
        );
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }
    fn queue(self, id: String, hash: String, glb: Vec<u8>) {
        lattice_base::resource::tasks::spawn(
            "spatial-blender",
            lattice_base::resource::WorkClass::Foreground,
            async move {
                if self.transition(&id, Transition::Start).is_err() {
                    return;
                }
                let conversion = blender::convert(&self.dir, &id, &hash, glb);
                tokio::pin!(conversion);
                let result = loop {
                    tokio::select! {
                        result=&mut conversion=>break result.and_then(|(bytes,report)|self.finish(&id,"blend",&bytes,Some(report))),
                        _=tokio::time::sleep(std::time::Duration::from_millis(250))=>{
                            if !self.job(&id).is_ok_and(|job|job["status"]=="running"){return}
                        }
                    }
                };
                if let Err(e) = result {
                    let _ = self.transition(&id, Transition::Fail(e.1));
                }
            },
        );
    }
}

fn public(mut v: Value) -> Value {
    if let Some(m) = v.as_object_mut() {
        m.remove("approval_token_hash");
        m.remove("request_sha256");
    }
    if v["status"] == "completed" {
        let id = v["job_id"].as_str().unwrap_or_default();
        v["download_url"] = json!(format!("/api/spatial/exports/{id}/download"));
    }
    v
}
fn replay(v: Value, hash: &str) -> Api<(Code, Json<Value>)> {
    if v["request_sha256"] != hash {
        return Err(Failure(Code::CONFLICT, "idempotency_conflict"));
    }
    Ok((
        if v["status"] == "completed" {
            Code::CREATED
        } else {
            Code::ACCEPTED
        },
        Json(public(v)),
    ))
}

pub(super) async fn create(
    a: Access,
    headers: HeaderMap,
    Json(r): Json<Request>,
) -> Api<(Code, Json<Value>)> {
    let blend = match r.format.as_str() {
        "blend" => true,
        "glb" => false,
        _ => return Err(BAD),
    };
    let key = headers
        .get("x-lattice-idempotency-key")
        .map(|v| {
            v.to_str()
                .ok()
                .filter(|s| !s.trim().is_empty() && s.len() <= 256)
                .ok_or(BAD)
        })
        .transpose()?;
    let request_hash = sha256_text(&json!(&r).to_string());
    if let Some(k) = key {
        if let Some(job) = a.graph.spatial_export_by_key(&a.partition, k)? {
            return replay(job, &request_hash);
        }
    }
    let input = a.scene(&r).await?;
    let glb = encode_spatial_glb(&input).map_err(|_| INTERNAL)?;
    let id = random_id()?;
    let mut token = None;
    let mut hash = String::new();
    if blend {
        let bridge = Bridge::inspect(&a.dir).await?;
        hash = bridge.require()?.to_owned();
        if !bridge.approved {
            if !a.owner {
                return Err(DENIED);
            }
            token = Some(json!([random_id()?, hash, &r]).to_string());
        }
    }
    let token_hash = token.as_deref().map(sha256_text);
    let recorded = a.graph.record_spatial_export(
        &a.partition,
        &ExportRecord {
            id: &id,
            format: &r.format,
            snapshot_id: &r.snapshot_id,
            layout_version: LAYOUT_VERSION,
            request_sha256: &request_hash,
            key,
            token_hash: token_hash.as_deref(),
            nodes: input.nodes.len(),
            edges: input.edges.len(),
            engine_version: if blend { "5.3.1" } else { "1" },
        },
    )?;
    if !recorded {
        let existing = a
            .graph
            .spatial_export_by_key(&a.partition, key.ok_or(CONFLICT)?)?
            .ok_or(CONFLICT)?;
        return replay(existing, &request_hash);
    }
    if blend {
        let mut job = public(a.job(&id)?);
        if let Some(token) = token {
            job["approval_token"] = json!(token);
            job["binary_sha256"] = json!(hash);
        } else {
            a.queue(id, hash, glb);
        }
        return Ok((Code::ACCEPTED, Json(job)));
    }
    a.transition(&id, Transition::Start)?;
    if let Err(e) = a.finish(&id, "glb", &glb, None) {
        let _ = a.transition(&id, Transition::Fail(e.1));
        return Err(e);
    }
    Ok((Code::CREATED, Json(public(a.job(&id)?))))
}

#[derive(Deserialize)]
pub(super) struct Approval {
    #[serde(alias = "token")]
    approval_token: String,
    approve: Option<bool>,
}
pub(super) async fn approve(
    a: Access,
    Path(id): Path<String>,
    Json(input): Json<Approval>,
) -> Api<(Code, Json<Value>)> {
    if !a.owner {
        return Err(DENIED);
    }
    let job = a.job(&id)?;
    let expected = job["approval_token_hash"].as_str().ok_or(CONFLICT)?;
    if !lattice_auth::enterprise::constant_time_eq(
        expected.as_bytes(),
        sha256_text(&input.approval_token).as_bytes(),
    ) {
        return Err(DENIED);
    }
    if input.approve == Some(false) {
        a.transition(&id, Transition::Cancel)?;
        return Ok((Code::OK, Json(public(a.job(&id)?))));
    }
    let (_, hash, r): (String, String, Request) =
        serde_json::from_str(&input.approval_token).map_err(|_| BAD)?;
    let b = Bridge::inspect(&a.dir).await?;
    if !b.approved || b.require()? != hash {
        return Err(Failure(Code::CONFLICT, "binary_approval_required"));
    }
    let glb = encode_spatial_glb(&a.scene(&r).await?).map_err(|_| INTERNAL)?;
    a.transition(&id, Transition::Approve)?;
    let job = public(a.job(&id)?);
    a.queue(id, hash, glb);
    Ok((Code::ACCEPTED, Json(job)))
}

pub(super) async fn get_job(a: Access, Path(id): Path<String>) -> Api<Json<Value>> {
    Ok(Json(public(a.job(&id)?)))
}

pub(super) async fn events(a: Access, Path(id): Path<String>) -> Api<Response> {
    let first = a.job(&id)?;
    let stream = futures_util::stream::unfold(Some((a, id, Some(first))), |state| async move {
        let (a, id, first) = state?;
        let v = if let Some(v) = first {
            v
        } else {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            a.job(&id).ok()?
        };
        let active = matches!(
            v["status"].as_str(),
            Some("running" | "queued" | "waiting_approval")
        );
        let event = lattice_chat::sse::frame(Some("spatial_export"), &public(v));
        Some((
            Ok::<_, std::convert::Infallible>(event),
            active.then_some((a, id, None)),
        ))
    });
    Ok(lattice_chat::sse::stream_response(
        Body::from_stream(stream),
        &[("cache-control", "no-store")],
    ))
}

pub(super) async fn download(a: Access, Path(id): Path<String>) -> Api<Response> {
    let job = a.job(&id)?;
    if job["status"] != "completed" {
        return Err(CONFLICT);
    }
    let format = job["format"].as_str().ok_or(INTERNAL)?;
    let path = a.location(&id, format)?;
    if !path.symlink_metadata().is_ok_and(|m| m.is_file())
        || !lattice_vault::files::open(&path)
            .and_then(|file| file.size())
            .is_ok_and(|size| size <= LIMIT && job["bytes"] == size)
    {
        a.transition(&id, Transition::Expire)?;
        return Err(MISSING);
    }
    let bytes = lattice_vault::files::read(path)?;
    if job["sha256"] != sha256_bytes(&bytes) {
        a.transition(&id, Transition::Expire)?;
        return Err(MISSING);
    }
    let (mime, disposition) = if format == "glb" {
        ("model/gltf-binary", "attachment; filename=\"graph.glb\"")
    } else {
        (
            "application/octet-stream",
            "attachment; filename=\"graph.blend\"",
        )
    };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_DISPOSITION, disposition),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}
pub(super) async fn cancel(a: Access, Path(id): Path<String>) -> Api<Code> {
    let job = a.job(&id)?;
    let path = a.location(&id, job["format"].as_str().ok_or(INTERNAL)?)?;
    if job["status"] != "cancelled" {
        a.transition(&id, Transition::Cancel)?;
    }
    if let Err(e) = fs::remove_file(path) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(INTERNAL);
        }
    }
    Ok(Code::NO_CONTENT)
}
