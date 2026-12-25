//! Takes models, packs and data from a signed folder, for machines that reach no other one.
//!
//! Every file is copied beside its place while its checksum is taken. Only when all of them are
//! right does the first one move into place.

#![allow(clippy::result_large_err)]

use std::collections::BTreeMap;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use lattice_auth::audit::{append_audit_event, audit_log_path, begin_action};
use lattice_auth::org::OrgKey;
use lattice_auth::AuthState;
use lattice_backends::runtime::{offline as models, ModelRuntime};
use lattice_base::runtime::{lock, org_limits, sovereign};
use lattice_plugin_api::checksum::copy_exactly;
use lattice_plugin_api::offline::{
    Anchor, Catalog, Entry, PublishedLog, Purpose, SignedCatalog, CATALOG_FILE, LOG_FILE,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::packs::PacksState;

pub const MOUNTED: &[(&str, &str)] = &[
    ("GET", "/admin/offline-bundle"),
    ("POST", "/admin/offline-bundle"),
];

const FOLDER: &str = "offline";
const ANCHOR_FILE: &str = "anchor.json";
/// Where the pinned revisions of a model lie, inside its folder.
const OTHERS: &str = "revisions";
const LARGEST_LIST: u64 = 64 * 1024 * 1024;

/// How the last installation goes.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Progress {
    #[default]
    Idle,
    Running {
        bytes_done: u64,
        bytes_total: u64,
    },
    Done {
        installed: Value,
    },
    Failed {
        detail: String,
    },
}

/// Everything that an installation touches.
#[derive(Clone)]
pub struct OfflineBundles {
    auth: Arc<AuthState>,
    data_dir: PathBuf,
    models: Arc<ModelRuntime>,
    packs: PacksState,
    progress: Arc<Mutex<Progress>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    /// The folder of the bundle, on this machine.
    path: PathBuf,
    /// The key of the organization, for the first bundle of a machine that nobody manages.
    #[serde(default)]
    key: Option<OrgKey>,
}

/// A bundle whose signature, log and place in the log are right.
pub struct Admitted {
    pub catalog: Catalog,
    pub anchor: Anchor,
}

fn read_list<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let told = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let size = std::fs::metadata(path).map_err(|error| told(&error))?.len();
    if size > LARGEST_LIST {
        return Err(told(&"the file is too large"));
    }
    let text = std::fs::read(path).map_err(|error| told(&error))?;
    serde_json::from_slice(&text).map_err(|error| told(&error))
}

fn read_anchor(path: &Path) -> Result<Anchor, String> {
    if path.try_exists().map_err(|error| error.to_string())? {
        read_list(path)
    } else {
        Ok(Anchor::default())
    }
}

/// Checks the lists of a bundle. The key of the organization that manages the machine comes
/// before every other one, then the key that was given, then the one that this machine knows.
pub fn admit(
    folder: &Path,
    mut anchor: Anchor,
    holder: Option<OrgKey>,
    given: Option<OrgKey>,
) -> Result<Admitted, String> {
    let signed: SignedCatalog = read_list(&folder.join(CATALOG_FILE))?;
    let log: PublishedLog = read_list(&folder.join(LOG_FILE))?;
    let named = |key: OrgKey| {
        let bytes = key.bytes().ok_or("the public key is not 64 hex digits")?;
        Ok::<_, String>((key.organization_id, bytes))
    };
    let given = given.map(named).transpose()?;
    let (organization, key) = match (holder.map(named).transpose()?, given) {
        (Some(holder), Some(given)) if holder != given => {
            return Err("another organization manages this machine".into())
        }
        (Some(holder), _) => holder,
        (None, Some(given)) => given,
        (None, None) => {
            let organization = signed
                .claimed_organization()
                .ok_or("the catalog cannot be read")?;
            let key = anchor
                .key(&organization)
                .ok_or("the first bundle needs the public key of its organization")?;
            (organization, key)
        }
    };
    let catalog = anchor
        .admit(&organization, &key, &signed, &log)
        .map_err(|error| error.to_string())?;
    Ok(Admitted { catalog, anchor })
}

/// Files that wait beside their places. What did not move into place is removed again.
#[derive(Default)]
struct Staged {
    moves: Vec<(PathBuf, PathBuf)>,
}

impl Staged {
    fn add(&mut self, target: PathBuf) -> Result<PathBuf, String> {
        let name = target
            .file_name()
            .ok_or("a file has no place")?
            .to_string_lossy()
            .into_owned();
        let parent = target.parent().ok_or("a file has no place")?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{}: {error}", parent.display()))?;
        let waiting = parent.join(format!(".{name}.arriving"));
        remove(&waiting).map_err(|error| format!("{}: {error}", waiting.display()))?;
        self.moves.push((waiting.clone(), target));
        Ok(waiting)
    }

    /// Moves everything into place. The version before stays until the new one is there.
    fn settle(mut self) -> Result<(), String> {
        for (waiting, target) in std::mem::take(&mut self.moves) {
            let before = waiting.with_extension("before");
            let step = || -> std::io::Result<()> {
                remove(&before)?;
                let replaces = target.try_exists()?;
                let (others, kept) = (target.join(OTHERS), waiting.join(OTHERS));
                // WHY: a model without a pinned revision shares its folder with the pinned ones.
                if others.is_dir() && !kept.exists() {
                    std::fs::rename(&others, &kept)?;
                }
                if replaces {
                    std::fs::rename(&target, &before)?;
                }
                if let Err(error) = std::fs::rename(&waiting, &target) {
                    if replaces {
                        std::fs::rename(&before, &target)?;
                    }
                    return Err(error);
                }
                remove(&before)
            };
            step().map_err(|error| format!("{}: {error}", target.display()))?;
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        for (waiting, _) in &self.moves {
            if let Err(error) = remove(waiting) {
                tracing::warn!(path = %waiting.display(), %error, "a half-copied file was left behind");
            }
        }
    }
}

fn remove(path: &Path) -> std::io::Result<()> {
    let removed = if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    match removed {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Copies one file of the bundle, and refuses it unless it is exactly the one that was signed.
fn copy(folder: &Path, entry: &Entry, to: &Path) -> Result<(), String> {
    let from = entry.file_in(folder);
    let told =
        |error: &dyn std::fmt::Display| format!("{} ({}): {error}", entry.name, entry.sha256);
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|error| told(&error))?;
    }
    let source = std::fs::File::open(&from).map_err(|error| told(&error))?;
    let size = source.metadata().map_err(|error| told(&error))?.len();
    if size != entry.bytes {
        return Err(told(&format!(
            "the file has {size} bytes and {} were signed",
            entry.bytes
        )));
    }
    let mut target = std::fs::File::create(to).map_err(|error| told(&error))?;
    let sum = copy_exactly(&mut BufReader::new(source), &mut target, entry.bytes)
        .map_err(|error| told(&error))?;
    if sum != entry.sha256 {
        return Err(told(&"the file is not the one that was signed"));
    }
    target.sync_all().map_err(|error| told(&error))
}

impl OfflineBundles {
    pub fn new(
        auth: Arc<AuthState>,
        data_dir: &Path,
        models: Arc<ModelRuntime>,
        packs: PacksState,
    ) -> Self {
        Self {
            auth,
            data_dir: data_dir.to_path_buf(),
            models,
            packs,
            progress: Arc::default(),
        }
    }

    fn anchor_file(&self) -> PathBuf {
        self.data_dir.join(FOLDER).join(ANCHOR_FILE)
    }

    fn admit(&self, request: &Request) -> Result<Admitted, String> {
        let anchor = read_anchor(&self.anchor_file())?;
        admit(
            &request.path,
            anchor,
            self.auth.org().holder_key(),
            request.key.clone(),
        )
    }

    fn step(&self, bytes: u64) {
        if let Progress::Running { bytes_done, .. } = &mut *lock(&self.progress) {
            *bytes_done += bytes;
        }
    }

    fn install(&self, folder: &Path, admitted: &Admitted) -> Result<Value, String> {
        let mut staged = Staged::default();
        let mut arriving: BTreeMap<(&str, &str), PathBuf> = BTreeMap::new();
        let mut bundles = Vec::new();
        let (mut data, mut other) = (Vec::new(), Vec::new());
        let incoming = self.data_dir.join(FOLDER).join("incoming");
        for entry in &admitted.catalog.entries {
            let to = match &entry.purpose {
                Purpose::Model {
                    repo,
                    revision,
                    file,
                } => {
                    let model = (repo.as_str(), revision.as_str());
                    let folder = match arriving.get(&model) {
                        Some(folder) => folder.clone(),
                        None => {
                            let folder = staged.add(self.models.place_of(repo, revision)?)?;
                            arriving.insert(model, folder.clone());
                            folder
                        }
                    };
                    folder.join(file)
                }
                Purpose::Pack => {
                    let waiting = incoming.join(entry.sha256.to_string());
                    bundles.push((entry, waiting.clone()));
                    waiting
                }
                Purpose::Data { to } => {
                    data.push(to.clone());
                    staged.add(self.data_dir.join(to))?
                }
                Purpose::Other => {
                    other.push(json!({"name": entry.name, "sha256": entry.sha256,
                        "path": entry.file_in(folder)}));
                    incoming.join("checked")
                }
            };
            copy(folder, entry, &to)?;
            if entry.purpose == Purpose::Other {
                remove(&to).map_err(|error| error.to_string())?;
            }
            self.step(entry.bytes);
        }
        for ((repo, revision), folder) in &arriving {
            models::finish(folder, repo, revision)?;
        }
        let models: Vec<Value> = arriving
            .keys()
            .map(|(repo, revision)| json!({"repo": repo, "revision": revision}))
            .collect();
        staged.settle()?;
        let mut packs = Vec::new();
        for (entry, bundle) in bundles {
            let receipt = self
                .packs
                .install_file(&bundle)
                .map_err(|error| format!("{}: {}", entry.name, error.message))?;
            packs.push(json!({"id": receipt.id, "version": receipt.version}));
        }
        Ok(json!({"catalog": admitted.catalog.name,
            "organization_id": admitted.catalog.organization_id,
            "models": models, "packs": packs, "data": data, "only_checked": other}))
    }

    /// Remembers the log before anything of the bundle is used.
    fn remember(&self, anchor: &Anchor) -> Result<(), String> {
        let path = self.anchor_file();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let text = serde_json::to_string(anchor).map_err(|error| error.to_string())?;
        lattice_auth::atomic::try_write_text(&path, &text).map_err(|error| error.to_string())
    }

    fn run(&self, folder: &Path, admitted: &Admitted, actor: &str) {
        let outcome = self
            .remember(&admitted.anchor)
            .and_then(|()| self.install(folder, admitted));
        let incoming = self.data_dir.join(FOLDER).join("incoming");
        if let Err(error) = remove(&incoming) {
            tracing::warn!(%error, "files of an offline bundle were left behind");
        }
        let (event, fields, progress) = match outcome {
            Ok(installed) => (
                "offline_bundle_installed",
                installed.clone(),
                Progress::Done { installed },
            ),
            Err(detail) => (
                "offline_bundle_failed",
                json!({"detail": detail}),
                Progress::Failed { detail },
            ),
        };
        let mut fields = fields.as_object().cloned().unwrap_or_default();
        fields.insert("actor_email".into(), json!(actor));
        append_audit_event(&audit_log_path(&self.data_dir), event, fields);
        *lock(&self.progress) = progress;
    }

    fn describe(&self) -> Value {
        json!({
            "network": {
                "profile": sovereign::profile().map(sovereign::SetBy::as_str),
                "outside_allowed": org_limits::current().outside_network
                    && !lattice_egress::offline(),
                "programs_confined": lattice_egress::child::is_enforced(),
            },
            "install": *lock(&self.progress),
        })
    }
}

pub fn router(state: OfflineBundles) -> Router {
    Router::new()
        .route("/admin/offline-bundle", get(show).post(install))
        .with_state(state)
}

async fn show(
    State(state): State<OfflineBundles>,
    headers: HeaderMap,
) -> Result<Response, Response> {
    state.auth.require_admin(&headers)?;
    Ok(Json(state.describe()).into_response())
}

async fn install(
    State(state): State<OfflineBundles>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Response> {
    let admin = state.auth.require_admin(&headers)?;
    let refuse = |status: StatusCode, detail: String| {
        (status, Json(json!({ "detail": detail }))).into_response()
    };
    let request: Request = serde_json::from_slice(&body)
        .map_err(|error| refuse(StatusCode::UNPROCESSABLE_ENTITY, error.to_string()))?;
    if !request.path.is_absolute() {
        return Err(refuse(
            StatusCode::UNPROCESSABLE_ENTITY,
            "the folder needs its full path".into(),
        ));
    }
    let before = {
        let mut progress = lock(&state.progress);
        if matches!(*progress, Progress::Running { .. }) {
            return Err(refuse(
                StatusCode::CONFLICT,
                "another bundle is being installed".into(),
            ));
        }
        std::mem::replace(
            &mut *progress,
            Progress::Running {
                bytes_done: 0,
                bytes_total: 0,
            },
        )
    };
    let worker = state.clone();
    let started = tokio::task::spawn_blocking(move || {
        let admitted = worker
            .admit(&request)
            .map_err(|why| (StatusCode::UNPROCESSABLE_ENTITY, why))?;
        let mut fields = serde_json::Map::new();
        fields.insert("actor_email".into(), json!(admin.email));
        fields.insert("catalog".into(), json!(admitted.catalog.name));
        fields.insert(
            "organization_id".into(),
            json!(admitted.catalog.organization_id),
        );
        begin_action(&worker.data_dir, "offline_bundle_installed", fields)
            .map_err(|why| (StatusCode::SERVICE_UNAVAILABLE, why))?;
        Ok((request.path, admitted, admin.email))
    })
    .await
    .unwrap_or_else(|error| Err((StatusCode::INTERNAL_SERVER_ERROR, error.to_string())));
    let (folder, admitted, actor) = match started {
        Ok(started) => started,
        Err((status, why)) => {
            *lock(&state.progress) = before;
            return Err(refuse(status, why));
        }
    };
    *lock(&state.progress) = Progress::Running {
        bytes_done: 0,
        bytes_total: admitted
            .catalog
            .entries
            .iter()
            .fold(0, |sum, entry| sum.saturating_add(entry.bytes)),
    };
    let worker = state.clone();
    // WHY: large models take longer than any request may; the caller asks how it goes.
    drop(tokio::task::spawn_blocking(move || {
        worker.run(&folder, &admitted, &actor);
    }));
    Ok((StatusCode::ACCEPTED, Json(state.describe())).into_response())
}
