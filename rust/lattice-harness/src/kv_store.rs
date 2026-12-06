use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const DEFAULT_KV_CACHE_BUDGET_BYTES: u64 = 4 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KvCombo {
    pub engine_build: String,
    pub kv_format: String,
    pub flash_attn: bool,
}

#[derive(Debug, Clone, Default)]
pub struct KvRestorePolicy {
    verified: HashSet<KvCombo>,
}

impl KvRestorePolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_verified(&mut self, combo: KvCombo) {
        self.verified.insert(combo);
    }

    pub fn is_allowed(&self, combo: &KvCombo) -> bool {
        self.verified.contains(combo)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KvSlotKey {
    pub model_digest: String,
    pub template_hash: String,
    pub workspace_id: String,
    pub cache_key: String,
}

pub struct KvSessionStore {
    root: PathBuf,
    budget_bytes: u64,
}

impl KvSessionStore {
    pub fn new(data_dir: &Path, budget_bytes: u64) -> Self {
        Self {
            root: data_dir.join("kv_cache"),
            budget_bytes: budget_bytes.max(1024),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn slot_path(&self, key: &KvSlotKey) -> Result<PathBuf, String> {
        let model = sanitize_segment(&key.model_digest)?;
        let tmpl = sanitize_segment(&key.template_hash)?;
        let ws = sanitize_segment(&key.workspace_id)?;
        let ck = sanitize_segment(&key.cache_key)?;
        Ok(self
            .root
            .join(model)
            .join(tmpl)
            .join(ws)
            .join(format!("{ck}.slot")))
    }

    pub fn write_slot(&self, key: &KvSlotKey, bytes: &[u8]) -> Result<PathBuf, String> {
        let path = self.slot_path(key)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            restrict_dir_permissions(&self.root);
            restrict_dir_permissions(parent);
        }
        let tmp = path.with_extension("slot.tmp");
        fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        self.enforce_budget(Some(&path))?;
        Ok(path)
    }

    pub fn read_slot(
        &self,
        key: &KvSlotKey,
        combo: &KvCombo,
        policy: &KvRestorePolicy,
    ) -> Result<Option<Vec<u8>>, String> {
        if !policy.is_allowed(combo) {
            return Err(
                "KV restore refused for unverified engine/KV/flash-attention combination"
                    .to_string(),
            );
        }
        let path = self.slot_path(key)?;
        if !path.is_file() {
            return Ok(None);
        }
        fs::read(&path).map(Some).map_err(|e| e.to_string())
    }

    pub fn purge_workspace(&self, workspace_id: &str) -> Result<usize, String> {
        let ws = sanitize_segment(workspace_id)?;
        if !self.root.is_dir() {
            return Ok(0);
        }
        let mut removed = 0usize;
        let mut stack = vec![self.root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().and_then(|n| n.to_str()) == Some(ws) {
                        fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
                        removed += 1;
                    } else {
                        stack.push(path);
                    }
                }
            }
        }
        Ok(removed)
    }

    pub fn total_bytes(&self) -> u64 {
        collect_slots(&self.root)
            .iter()
            .map(|(_, len, _)| *len)
            .sum()
    }

    fn enforce_budget(&self, protect: Option<&Path>) -> Result<(), String> {
        let mut files = collect_slots(&self.root);
        let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
        if total <= self.budget_bytes {
            return Ok(());
        }
        files.sort_by_key(|(_, _, modified)| *modified);
        for (path, len, _) in files {
            if total <= self.budget_bytes {
                break;
            }
            if protect == Some(path.as_path()) {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
        Ok(())
    }
}

fn sanitize_segment(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(format!("invalid KV cache key segment `{raw}`"));
    }
    Ok(trimmed)
}

fn collect_slots(root: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|s| s.to_str()) == Some("slot") {
                if let Ok(meta) = entry.metadata() {
                    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    out.push((path, meta.len(), modified));
                }
            }
        }
    }
    out
}

#[cfg(unix)]
fn restrict_dir_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_dir_permissions(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kv_store_enforces_verification_budget_traversal_and_workspace_purge() {
        let dir = std::env::temp_dir().join(format!("lattice-kv-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = KvSessionStore::new(&dir, 1500);
        let k1 = KvSlotKey {
            model_digest: "m1".into(),
            template_hash: "t1".into(),
            workspace_id: "ws-a".into(),
            cache_key: "slot-1".into(),
        };
        let k2 = KvSlotKey {
            cache_key: "slot-2".into(),
            ..k1.clone()
        };
        store.write_slot(&k1, &[1u8; 900]).expect("w1");
        store.write_slot(&k2, &[2u8; 900]).expect("w2");
        assert!(store.total_bytes() <= 1500);

        let combo = KvCombo {
            engine_build: "9270".into(),
            kv_format: "q8_0".into(),
            flash_attn: true,
        };
        let mut policy = KvRestorePolicy::new();
        assert!(store.read_slot(&k2, &combo, &policy).is_err());
        policy.record_verified(combo.clone());
        assert_eq!(
            store.read_slot(&k2, &combo, &policy).expect("read"),
            Some(vec![2u8; 900])
        );

        let bad = KvSlotKey {
            workspace_id: "../escape".into(),
            ..k1.clone()
        };
        assert!(store.slot_path(&bad).is_err());

        let purged = store.purge_workspace("ws-a").expect("purge");
        assert_eq!(purged, 1);
        assert_eq!(store.total_bytes(), 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
