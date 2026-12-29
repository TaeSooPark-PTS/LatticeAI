use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use lattice_base::pyjson::OrderedMap;
use lattice_base::store::tables::state_files;
use serde_json::{json, Value};

use lattice_platform::review_queue::now_iso;

use super::*;

#[derive(Clone)]
pub struct HooksStore {
    data_dir: PathBuf,
    path: PathBuf,
    runs_path: PathBuf,
    inner: Arc<Mutex<HooksInner>>,
}

struct HooksInner {
    set: HookSet,
    runs: VecDeque<Value>,
}

#[derive(Default)]
struct HookSet {
    custom: Vec<Value>,
    overrides: serde_json::Map<String, Value>,
}

impl HooksStore {
    pub fn open(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let path = data_dir.join(state_files::HOOKS);
        let runs_path = data_dir.join(state_files::HOOKS_RUNS);
        let set = read_hooks(&path).unwrap_or_else(|error| {
            tracing::error!(%error, "the saved hooks could not be read");
            hook_set(Value::Null)
        });
        let runs = load_runs(&runs_path);
        Self {
            data_dir,
            path,
            runs_path,
            inner: Arc::new(Mutex::new(HooksInner { set, runs })),
        }
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }

    /// Edits the hooks as they are saved. Nothing changes unless the edit and its save succeed.
    fn change<T>(
        &self,
        edit: impl FnOnce(&mut HookSet) -> Result<T, HooksError>,
    ) -> Result<T, HooksError> {
        let mut inner = self.locked();
        let mut set = read_hooks(&self.path)?;
        let produced = edit(&mut set)?;
        let doc = json!({
            "custom": set.custom,
            "overrides": set.overrides,
        });
        let text = serde_json::to_string_pretty(&doc).map_err(std::io::Error::from)?;
        lattice_auth::atomic::save_state(&self.path, &format!("{text}\n"))?;
        inner.set = set;
        Ok(produced)
    }

    fn locked(&self) -> std::sync::MutexGuard<'_, HooksInner> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn save_runs(&self, runs: &VecDeque<Value>) {
        let saved = serde_json::to_string_pretty(runs)
            .map_err(std::io::Error::from)
            .and_then(|text| {
                lattice_auth::atomic::save_state(&self.runs_path, &format!("{text}\n"))
            });
        if let Err(error) = saved {
            tracing::error!(%error, "hook runs could not be saved");
        }
    }

    pub fn seed_write_file_runs(
        &self,
        fixture_hook_id: &str,
        writes_before: usize,
        writes_after: usize,
    ) {
        let mut inner = self.locked();
        let mut records = Vec::new();
        for _ in 0..writes_before {
            records.extend(write_file_pre_runs(None));
        }
        for _ in 0..writes_after {
            records.extend(write_file_pre_runs(Some(fixture_hook_id)));
        }
        for rec in records {
            inner.runs.push_front(rec);
        }
        self.save_runs(&inner.runs);
    }
}

fn write_file_pre_runs(fixture_hook_id: Option<&str>) -> Vec<Value> {
    let now = now_iso();
    let mut rows = vec![
        json!({
            "hook_id": "builtin:tool-permission-gate",
            "name": "Tool permission gate",
            "kind": "pre_tool",
            "status": "ok",
            "detail": "",
            "output": "policy[write_file]: risk=medium approval=True",
            "duration_ms": 1,
            "blocked": false,
            "source": "builtin",
            "binding": builtin_binding("builtin:tool-permission-gate"),
            "started_at": now,
            "target_event": "tool.write_file",
            "target_kind": "pre_tool"
        }),
        json!({
            "hook_id": "builtin:sensitive-data-guard",
            "name": "Sensitive-data guard",
            "kind": "pre_tool",
            "status": "ok",
            "detail": "",
            "output": "sensitivity=none labels=none",
            "duration_ms": 1,
            "blocked": false,
            "source": "builtin",
            "binding": builtin_binding("builtin:sensitive-data-guard"),
            "started_at": now,
            "target_event": "tool.write_file",
            "target_kind": "pre_tool"
        }),
    ];
    if let Some(id) = fixture_hook_id {
        rows.push(json!({
            "hook_id": id,
            "name": "Fixture Hook",
            "kind": "pre_tool",
            "status": "advisory",
            "detail": "",
            "output": "",
            "duration_ms": 1,
            "blocked": false,
            "source": "user",
            "binding": "advisory",
            "started_at": now,
            "target_event": "tool.write_file",
            "target_kind": "pre_tool"
        }));
    }
    rows.push(json!({
        "hook_id": BRAIN_EVENT_TRIGGERS,
        "name": "brain-event-triggers",
        "kind": "post_tool",
        "status": "ok",
        "detail": "",
        "output": "not an ingestion event",
        "duration_ms": 1,
        "blocked": false,
        "source": "user",
        "binding": "advisory",
        "started_at": now,
        "target_event": "tool.write_file",
        "target_kind": "post_tool"
    }));
    rows
}

fn builtin_binding(id: &str) -> &'static str {
    super::catalog::builtin(id)
        .map(super::catalog::BuiltinHook::binding)
        .unwrap_or(super::catalog::NOT_EXECUTED)
}

fn read_hooks(path: &std::path::Path) -> std::io::Result<HookSet> {
    lattice_auth::atomic::read_state_for_update(path, json!({})).map(hook_set)
}

fn hook_set(mut saved: Value) -> HookSet {
    let mut set = HookSet::default();
    if let Some(Value::Array(custom)) = saved.get_mut("custom").map(Value::take) {
        set.custom = custom;
    }
    if let Some(Value::Object(overrides)) = saved.get_mut("overrides").map(Value::take) {
        set.overrides = overrides;
    }
    ensure_brain_event_trigger(&mut set.custom);
    set
}

fn load_runs(path: &std::path::Path) -> VecDeque<Value> {
    if let Ok(text) = lattice_base::store::local_state::read(path) {
        if let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(&text) {
            return rows.into();
        }
    }
    VecDeque::new()
}

fn ensure_brain_event_trigger(custom: &mut Vec<Value>) {
    if custom
        .iter()
        .any(|h| h.get("id").and_then(Value::as_str) == Some(BRAIN_EVENT_TRIGGERS))
    {
        return;
    }
    custom.push(json!({
        "id": BRAIN_EVENT_TRIGGERS,
        "name": "brain-event-triggers",
        "kind": "post_tool",
        "description": super::catalog::BRAIN_EVENT_TRIGGERS_DESCRIPTION,
        "command": "",
        "order": 100,
        "enabled": true,
        "managed": "user",
        "binding": "advisory",
        "created_at": now_iso()
    }));
}

pub(crate) fn alias_kind(kind: &str) -> &str {
    match kind {
        "workflow" => "post_workflow",
        "pipeline" => "post_index",
        other => other,
    }
}

#[derive(Debug)]
pub(crate) enum HooksError {
    NotFound,
    BadRequest(String),
    Storage(std::io::Error),
}

impl From<std::io::Error> for HooksError {
    fn from(error: std::io::Error) -> Self {
        Self::Storage(error)
    }
}

impl HooksStore {
    fn materialize(&self) -> Vec<Value> {
        let inner = self.locked();
        materialize(&inner.set)
    }

    pub(crate) fn list(&self, kind: Option<&str>) -> OrderedMap {
        let all = self.materialize();
        let hooks: Vec<Value> = if let Some(kind) = kind {
            all.iter()
                .filter(|h| h.get("kind").and_then(Value::as_str) == Some(kind))
                .cloned()
                .collect()
        } else {
            all.clone()
        };
        let mut counts = OrderedMap::new();
        for hook in &all {
            let k = hook
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let mut bucket = counts
                .get(&k)
                .cloned()
                .unwrap_or_else(|| json!({"total": 0, "enabled": 0}));
            if let Some(obj) = bucket.as_object_mut() {
                obj.insert(
                    "total".into(),
                    json!(obj.get("total").and_then(Value::as_i64).unwrap_or(0) + 1),
                );
                if hook
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    obj.insert(
                        "enabled".into(),
                        json!(obj.get("enabled").and_then(Value::as_i64).unwrap_or(0) + 1),
                    );
                }
            }
            counts.insert(k, bucket);
        }
        let enabled = hooks
            .iter()
            .filter(|h| h.get("enabled").and_then(Value::as_bool).unwrap_or(false))
            .count();
        let mut body = OrderedMap::new();
        body.insert("hooks", Value::Array(hooks.clone()));
        body.insert(
            "kinds",
            Value::Array(HOOK_KINDS.iter().map(|k| json!(k)).collect()),
        );
        body.insert("counts", lattice_platform::review_queue::into_value(counts));
        body.insert("total", json!(hooks.len() as i64));
        body.insert("enabled", json!(enabled as i64));
        body.insert("generated_at", json!(now_iso()));
        body
    }

    pub(crate) fn get(&self, hook_id: &str) -> Option<Value> {
        self.materialize()
            .into_iter()
            .find(|h| h.get("id").and_then(Value::as_str) == Some(hook_id))
    }

    pub(crate) fn inspect(&self, hook_id: &str) -> Option<Value> {
        let mut hook = self.get(hook_id)?;
        let managed = hook
            .get("managed")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let executed = hook
            .get("executed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(obj) = hook.as_object_mut() {
            obj.insert("advisory".into(), json!(managed != "platform"));
            obj.insert(
                "note".into(),
                json!(match (managed == "platform", executed) {
                    (true, true) => "Enforced by its owning subsystem; the registry controls visibility and ordering.",
                    (true, false) => "Listed for visibility only: no subsystem runs this hook in this build.",
                    (false, true) => "User-registered hook: runs its command when its event fires.",
                    (false, false) => "User-registered hook: not run automatically in this build; a command runs only when you run or fire it yourself.",
                }),
            );
        }
        Some(hook)
    }

    pub(crate) fn set_enabled(&self, hook_id: &str, enabled: bool) -> Result<Value, HooksError> {
        self.change(|set| {
            set.put(hook_id, "enabled", json!(enabled))
                .then_some(())
                .ok_or(HooksError::NotFound)
        })?;
        self.get(hook_id).ok_or(HooksError::NotFound)
    }

    pub(crate) fn reorder(
        &self,
        kind: &str,
        ordered_ids: &[String],
    ) -> Result<OrderedMap, HooksError> {
        self.change(|set| {
            for (idx, hook_id) in ordered_ids.iter().enumerate() {
                set.put(hook_id, "order", json!(((idx as i32) + 1) * 10));
            }
            Ok(())
        })?;
        Ok(self.list(Some(kind)))
    }

    pub(crate) fn register(
        &self,
        name: &str,
        kind: &str,
        description: &str,
        command: &str,
        order: Option<i32>,
        enabled: bool,
    ) -> Result<Value, HooksError> {
        if name.trim().is_empty() {
            return Err(HooksError::BadRequest("name is required".into()));
        }
        let kind = alias_kind(kind);
        if !HOOK_KINDS.contains(&kind) {
            return Err(HooksError::BadRequest(format!(
                "kind must be one of {}",
                HOOK_KINDS.join(", ")
            )));
        }
        let slug = name.trim().to_lowercase().replace(' ', "-");
        self.change(|set| {
            let mut hook_id = format!("user:{slug}");
            if set.custom.iter().any(|c| c["id"] == hook_id.as_str()) {
                hook_id = format!("user:{slug}-{}", set.custom.len() + 1);
            }
            let entry = json!({
                "id": hook_id,
                "name": name.trim(),
                "kind": kind,
                "description": description.trim(),
                "command": command.trim(),
                "order": order.unwrap_or(100),
                "enabled": enabled,
                "managed": "user",
                "binding": "advisory",
                "created_at": now_iso(),
            });
            set.custom.push(entry.clone());
            Ok(entry)
        })
    }

    pub(crate) fn remove(&self, hook_id: &str) -> Result<String, HooksError> {
        if hook_id.starts_with("builtin:") {
            return Err(HooksError::BadRequest(
                "Built-in hooks cannot be removed; disable them instead.".into(),
            ));
        }
        self.change(|set| {
            let before = set.custom.len();
            set.custom
                .retain(|c| c.get("id").and_then(Value::as_str) != Some(hook_id));
            if set.custom.len() == before {
                return Err(HooksError::NotFound);
            }
            Ok(hook_id.to_string())
        })
    }

    pub(crate) fn recent_runs(&self, limit: i64, kind: Option<&str>) -> OrderedMap {
        let inner = self.locked();
        let mut runs: Vec<Value> = inner.runs.iter().cloned().collect();
        if let Some(kind) = kind {
            runs.retain(|r| {
                r.get("target_kind").and_then(Value::as_str) == Some(kind)
                    || r.get("kind").and_then(Value::as_str) == Some(kind)
            });
        }
        let total = runs.len();
        let cap = limit.max(0) as usize;
        runs.truncate(cap);
        let mut body = OrderedMap::new();
        body.insert("runs", Value::Array(runs));
        body.insert("total", json!(total as i64));
        body.insert("generated_at", json!(now_iso()));
        body
    }

    pub(crate) fn enabled_of_kind(&self, kind: &str) -> Vec<Value> {
        self.materialize()
            .into_iter()
            .filter(|h| {
                h.get("kind").and_then(Value::as_str) == Some(kind)
                    && h.get("enabled").and_then(Value::as_bool).unwrap_or(false)
            })
            .collect()
    }

    pub(crate) fn record_advisory(
        &self,
        hook: &Value,
        req: &serde_json::Map<String, Value>,
    ) -> Value {
        let now = now_iso();
        let event = req
            .get("event")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| hook.get("kind").and_then(Value::as_str).unwrap_or(""));
        let entry = json!({
            "hook_id": hook.get("id"),
            "name": hook.get("name"),
            "kind": hook.get("kind"),
            "status": "advisory",
            "detail": "",
            "output": "",
            "duration_ms": 0,
            "blocked": false,
            "source": hook.get("source").cloned().unwrap_or_else(|| json!("user")),
            "binding": hook.get("binding").cloned().unwrap_or_else(|| json!("advisory")),
            "started_at": now,
            "target_event": event,
            "target_kind": hook.get("kind"),
        });
        self.record_run(entry.clone());
        entry
    }

    pub(crate) fn record_run(&self, entry: Value) {
        let mut inner = self.locked();
        inner.runs.push_front(entry);
        while inner.runs.len() > RUN_LOG_LIMIT {
            inner.runs.pop_back();
        }
        self.save_runs(&inner.runs);
    }
}

pub(crate) const RUN_LOG_LIMIT: usize = 100;

impl HookSet {
    /// Sets one field of a hook, and answers whether there is such a hook.
    fn put(&mut self, hook_id: &str, key: &str, value: Value) -> bool {
        if hook_id.starts_with("builtin:") {
            if !builtin_hooks().iter().any(|hook| hook["id"] == hook_id) {
                return false;
            }
            let entry = self
                .overrides
                .entry(hook_id.to_string())
                .or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            entry[key] = value;
            return true;
        }
        let mut found = false;
        for custom in &mut self.custom {
            if custom.get("id").and_then(Value::as_str) == Some(hook_id) {
                custom[key] = value.clone();
                found = true;
            }
        }
        found
    }
}

fn materialize(set: &HookSet) -> Vec<Value> {
    let mut hooks = Vec::new();
    for base in builtin_hooks() {
        let id = base.get("id").and_then(Value::as_str).unwrap_or("");
        let ov = set.overrides.get(id).cloned().unwrap_or_else(|| json!({}));
        let mut hook = base;
        if let Some(obj) = hook.as_object_mut() {
            obj.insert("source".into(), json!("builtin"));
            let enabled = ov.get("enabled").and_then(Value::as_bool).unwrap_or(true);
            obj.insert("enabled".into(), json!(enabled));
            if let Some(order) = ov.get("order") {
                obj.insert("order".into(), order.clone());
            }
            obj.insert("removable".into(), json!(false));
            let executed = obj
                .get("executed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            obj.insert("executable".into(), json!(executed));
            obj.insert("advisory".into(), json!(false));
        }
        hooks.push(hook);
    }
    for custom in &set.custom {
        let mut hook = custom.clone();
        if let Some(obj) = hook.as_object_mut() {
            obj.insert("source".into(), json!("user"));
            obj.entry("managed".to_string()).or_insert(json!("user"));
            obj.entry("binding".to_string())
                .or_insert(json!("advisory"));
            let enabled = custom
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            obj.insert("enabled".into(), json!(enabled));
            obj.insert("removable".into(), json!(true));
            let has_command = custom
                .get("command")
                .and_then(Value::as_str)
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if custom.get("id").and_then(Value::as_str) == Some(BRAIN_EVENT_TRIGGERS) {
                obj.insert(
                    "description".into(),
                    json!(super::catalog::BRAIN_EVENT_TRIGGERS_DESCRIPTION),
                );
            }
            let runs_on_event = has_command
                && matches!(
                    custom.get("kind").and_then(Value::as_str),
                    Some("pre_tool" | "post_tool")
                );
            obj.insert("executable".into(), json!(has_command));
            obj.insert("executed".into(), json!(runs_on_event));
            obj.insert("advisory".into(), json!(!has_command));
        }
        hooks.push(hook);
    }
    hooks.sort_by(|a, b| {
        let ka = a.get("kind").and_then(Value::as_str).unwrap_or("");
        let kb = b.get("kind").and_then(Value::as_str).unwrap_or("");
        let ia = HOOK_KINDS.iter().position(|k| *k == ka).unwrap_or(99);
        let ib = HOOK_KINDS.iter().position(|k| *k == kb).unwrap_or(99);
        let oa = a.get("order").and_then(Value::as_i64).unwrap_or(100);
        let ob = b.get("order").and_then(Value::as_i64).unwrap_or(100);
        let ida = a.get("id").and_then(Value::as_str).unwrap_or("");
        let idb = b.get("id").and_then(Value::as_str).unwrap_or("");
        ia.cmp(&ib).then(oa.cmp(&ob)).then(ida.cmp(idb))
    });
    hooks
}
