use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const WORKSPACE_OS_FILE: &str = "workspace_os.json";
const DEFAULT_WORKSPACE_ID: &str = "personal";
pub const MAX_STAGED_BYTES: usize = 400_000;
pub const MAX_DIFF_LINES: usize = 400;
pub const SMALL_TIER_DIFF_LINES: usize = 40;

#[derive(Debug, Clone)]
pub struct NewReviewItem {
    pub title: String,
    pub summary: String,
    pub source: String,
    pub kind: String,
    pub payload: Value,
    pub provenance: Value,
    pub user_email: Option<String>,
    pub workspace_id: Option<String>,
}

pub trait ProposalStore: std::fmt::Debug + Send + Sync {
    fn create(&self, item: &NewReviewItem) -> Result<Value, String>;
}

pub trait DocumentWriter: Send + Sync {
    fn mutate(&self, body: &mut dyn FnMut(&mut Value)) -> Result<(), String>;
}

static DOCUMENT_WRITER: std::sync::OnceLock<Arc<dyn DocumentWriter>> = std::sync::OnceLock::new();

pub fn install_document_writer(writer: Arc<dyn DocumentWriter>) -> bool {
    DOCUMENT_WRITER.set(writer).is_ok()
}

pub fn document_writer() -> Option<&'static Arc<dyn DocumentWriter>> {
    DOCUMENT_WRITER.get()
}

#[derive(Debug, Clone)]
pub struct JsonProposalStore {
    data_dir: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl JsonProposalStore {
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn from_env() -> Self {
        let configured = std::env::var("LATTICEAI_DATA_DIR").unwrap_or_default();
        if !configured.trim().is_empty() {
            return Self::new(PathBuf::from(configured.trim()));
        }
        let base = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| !home.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from(".ltcai"), |home| home.join(".ltcai"));
        Self::new(base)
    }

    pub fn state_path(&self) -> PathBuf {
        self.data_dir.join(WORKSPACE_OS_FILE)
    }
}

impl ProposalStore for JsonProposalStore {
    fn create(&self, item: &NewReviewItem) -> Result<Value, String> {
        if item.title.trim().is_empty() {
            return Err("title is required".into());
        }
        if let Some(writer) = document_writer() {
            let mut stored: Option<Value> = None;
            writer.mutate(&mut |state: &mut Value| {
                let built = build_review_item(item, &existing_ids(state));
                let Some(object) = state.as_object_mut() else {
                    return;
                };
                let rows = object.entry("review_items").or_insert_with(|| json!([]));
                if let Some(list) = rows.as_array_mut() {
                    list.push(built.clone());
                    stored = Some(built);
                }
            })?;
            return stored.ok_or_else(|| "workspace_os.json review_items is not a list".into());
        }
        let path = self.state_path();
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "proposal store lock poisoned")?;
        let mut state = read_state(&path);
        let stored = build_review_item(item, &existing_ids(&state));
        let rows = state
            .as_object_mut()
            .ok_or("workspace_os.json is not an object")?
            .entry("review_items")
            .or_insert_with(|| json!([]));
        rows.as_array_mut()
            .ok_or("workspace_os.json review_items is not a list")?
            .push(stored.clone());
        write_state(&path, &mut state)?;
        Ok(stored)
    }
}

fn existing_ids(state: &Value) -> Vec<String> {
    state
        .get("review_items")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get("id").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn build_review_item(item: &NewReviewItem, existing: &[String]) -> Value {
    let now = now_iso();
    let user_email = item
        .user_email
        .clone()
        .map_or(Value::Null, |email| json!(email));
    let mut item_id = review_id(item, &user_email, &now, None);
    let mut seq = 0u32;
    while existing.iter().any(|id| id == &item_id) {
        seq += 1;
        item_id = review_id(item, &user_email, &now, Some(seq));
    }
    json!({
        "id": item_id,
        "status": "pending",
        "title": item.title,
        "summary": item.summary,
        "source": item.source,
        "kind": item.kind,
        "payload": item.payload,
        "provenance": item.provenance,
        "snoozed_until": null,
        "user_email": user_email,
        "workspace_id": item.workspace_id.as_deref().unwrap_or(DEFAULT_WORKSPACE_ID),
        "created_at": now,
        "updated_at": now,
    })
}

fn review_id(item: &NewReviewItem, user_email: &Value, now: &str, seq: Option<u32>) -> String {
    let mut parts = vec![
        json!(item.title),
        json!(item.source),
        json!(item.kind),
        user_email.clone(),
        json!(now),
    ];
    if let Some(seq) = seq {
        parts.push(json!(seq));
    }
    let payload = serde_json::to_string(&Value::Array(parts)).unwrap_or_else(|_| "null".into());
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(payload.as_bytes()) {
        use std::fmt::Write as _;
        let _ = write!(digest, "{byte:02x}");
    }
    format!("review-{}", &digest[..16])
}

fn read_state(path: &Path) -> Value {
    if let Ok(text) = lattice_vault::files::read_to_string(path) {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            if value.is_object() {
                return value;
            }
        }
    }
    default_workspace_os()
}

fn default_workspace_os() -> Value {
    let now = now_iso();
    json!({
        "version": super::VERSION,
        "identity": "AI Workspace OS",
        "created_at": now,
        "updated_at": now,
        "active_workspace": DEFAULT_WORKSPACE_ID,
        "workspaces": {
            "personal": {
                "workspace_id": DEFAULT_WORKSPACE_ID,
                "id": DEFAULT_WORKSPACE_ID,
                "name": "Personal Workspace",
                "type": "personal",
                "owner_user_id": null,
                "members": [],
                "status": "active",
                "created_at": now,
                "updated_at": now
            }
        },
        "review_items": [],
        "workflows": [],
        "workflow_runs": [],
        "agent_runs": [],
        "timeline": []
    })
}

fn write_state(path: &Path, state: &mut Value) -> Result<(), String> {
    if let Some(object) = state.as_object_mut() {
        object.insert("version".into(), json!(super::VERSION));
        object.insert("updated_at".into(), json!(now_iso()));
    }
    let text = serde_json::to_string_pretty(state).map_err(|error| error.to_string())?;
    atomic_write(path, &format!("{text}\n"))
}

fn atomic_write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let mut temp = path.as_os_str().to_os_string();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let stored =
        lattice_vault::files::to_store(path, text.as_bytes()).map_err(|e| e.to_string())?;
    if let Err(error) = std::fs::write(&temp, stored) {
        let _ = std::fs::remove_file(&temp);
        return Err(error.to_string());
    }
    std::fs::rename(&temp, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        error.to_string()
    })
}

fn now_iso() -> String {
    lattice_base::pytime::now_iso()
}
