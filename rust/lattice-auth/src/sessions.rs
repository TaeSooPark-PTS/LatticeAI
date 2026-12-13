use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::clock::Clock;
use lattice_pycompat::pyjson::{dumps_indent2, OrderedMap};

pub const SESSION_TTL: f64 = 60.0 * 60.0 * 24.0;
pub const SESSION_REFRESH_THRESHOLD: f64 = 60.0 * 15.0;

pub fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("the OS RNG is required to issue a session");
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn hash_token(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn looks_hashed(key: &str) -> bool {
    key.len() == 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    path: PathBuf,
    ttl: f64,
    refresh_threshold: f64,
    clock: Clock,
    inner: Arc<SessionData>,
}

#[derive(Debug, Default)]
struct SessionData {
    sessions: Mutex<OrderedMap>,
    disk: Mutex<()>,
    scheduled: AtomicBool,
}

impl SessionStore {
    pub fn new(data_dir: &Path, ttl_seconds: f64, clock: Clock) -> Self {
        let path = data_dir.join("sessions.json");
        let store = Self {
            path,
            ttl: if ttl_seconds > 0.0 {
                ttl_seconds
            } else {
                SESSION_TTL
            },
            refresh_threshold: SESSION_REFRESH_THRESHOLD,
            clock,
            inner: Arc::new(SessionData::default()),
        };
        store.load();
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load(&self) {
        let text = match lattice_store::local_state::read(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                log_error("load", &err);
                return;
            }
        };
        let Ok(raw) = serde_json::from_str::<OrderedMap>(&text) else {
            tracing::warn!("Session load failed: invalid JSON.");
            return;
        };
        let mut sessions = OrderedMap::new();
        let mut changed = false;
        let now = self.clock.now();
        for (key, value) in raw.iter() {
            if self.expired(value, now) {
                changed = true;
            } else if looks_hashed(key) {
                sessions.insert(key, value.clone());
            } else {
                sessions.insert(hash_token(key), value.clone());
                changed = true;
            }
        }
        *self.inner.sessions.lock().expect("session lock") = sessions;
        if changed {
            self.schedule_persist();
        }
    }

    fn expired(&self, entry: &Value, now: f64) -> bool {
        entry_subject(entry).is_none() || now - entry_created_at(entry) > self.ttl
    }

    fn persist(&self, background: bool) -> std::io::Result<()> {
        let _disk = self.inner.disk.lock().expect("session persistence lock");
        if background {
            self.inner.scheduled.store(false, Ordering::Release);
        }
        self.persist_snapshot()
    }

    fn persist_snapshot(&self) -> std::io::Result<()> {
        let sessions = {
            let mut guard = self.inner.sessions.lock().expect("session lock");
            let now = self.clock.now();
            guard.retain(|_, entry| !self.expired(entry, now));
            guard.clone()
        };
        let text = dumps_indent2(&sessions).map_err(std::io::Error::other)?;
        lattice_store::local_state::write(&self.path, &text, crate::atomic::try_write_text)
    }

    fn schedule_persist(&self) {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            if !self.inner.scheduled.swap(true, Ordering::AcqRel) {
                let store = self.clone();
                runtime.spawn_blocking(move || {
                    if let Err(err) = store.persist(true) {
                        log_error("refresh", &err);
                    }
                });
            }
        } else if let Err(err) = self.persist(false) {
            log_error("refresh", &err);
        }
    }

    pub fn create(&self, subject: &str, email: Option<&str>) -> String {
        self.try_create(subject, email).unwrap_or_else(|err| {
            log_error("create", &err);
            String::new()
        })
    }

    pub fn try_create(&self, subject: &str, email: Option<&str>) -> std::io::Result<String> {
        let token = new_token();
        let key = hash_token(&token);
        let entry = json!([subject, self.clock.now(), email.unwrap_or(subject)]);
        let _disk = self.inner.disk.lock().expect("session persistence lock");
        self.inner
            .sessions
            .lock()
            .expect("session lock")
            .insert(key.clone(), entry);
        if let Err(err) = self.persist_snapshot() {
            self.inner
                .sessions
                .lock()
                .expect("session lock")
                .remove(&key);
            return Err(err);
        }
        Ok(token)
    }

    pub fn get_email(&self, token: &str) -> Option<String> {
        self.entry(token).and_then(|entry| entry_email(&entry))
    }

    pub fn get_subject(&self, token: &str) -> Option<String> {
        self.entry(token).and_then(|entry| entry_subject(&entry))
    }

    pub fn invalidate(&self, token: &str) {
        if let Err(err) = self.try_invalidate(token) {
            log_error("invalidate", &err);
        }
    }

    pub fn try_invalidate(&self, token: &str) -> std::io::Result<()> {
        self.inner
            .sessions
            .lock()
            .expect("session lock")
            .remove(&hash_token(token));
        self.persist(false)
    }

    pub fn revoke_for_email(&self, email: &str) -> usize {
        self.try_revoke_for_email(email).unwrap_or_else(|err| {
            log_error("revoke", &err);
            0
        })
    }

    pub fn try_revoke_for_email(&self, email: &str) -> std::io::Result<usize> {
        let needle = email.trim();
        if needle.is_empty() {
            return Ok(0);
        }
        let count = {
            let mut guard = self.inner.sessions.lock().expect("session lock");
            let before = guard.len();
            guard.retain(|_, entry| {
                !entry_email(entry)
                    .is_some_and(|candidate| candidate.trim().eq_ignore_ascii_case(needle))
            });
            before - guard.len()
        };
        self.persist(false)?;
        Ok(count)
    }

    pub fn len(&self) -> usize {
        self.inner.sessions.lock().expect("session lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn entry(&self, token: &str) -> Option<Value> {
        let now = self.clock.now();
        let key = hash_token(token);
        let mut guard = self.inner.sessions.lock().expect("session lock");
        let entry = guard.get(&key)?.clone();
        if self.expired(&entry, now) {
            guard.remove(&key);
            drop(guard);
            self.schedule_persist();
            return None;
        }
        if now - entry_created_at(&entry) > self.refresh_threshold {
            let refreshed = json!([entry_subject(&entry), now, entry_email(&entry)]);
            guard.insert(key, refreshed.clone());
            drop(guard);
            self.schedule_persist();
            return Some(refreshed);
        }
        Some(entry)
    }
}

pub(crate) fn log_error(operation: &str, err: &std::io::Error) {
    tracing::warn!("Session {operation} failed ({:?}).", err.kind());
}

fn entry_subject(entry: &Value) -> Option<String> {
    let items = entry.as_array()?;
    items.first().and_then(Value::as_str).map(str::to_string)
}

fn entry_email(entry: &Value) -> Option<String> {
    let items = entry.as_array()?;
    if items.len() >= 3 {
        if let Some(email) = items[2].as_str().filter(|value| !value.is_empty()) {
            return Some(email.to_string());
        }
    }
    entry_subject(entry)
}

fn entry_created_at(entry: &Value) -> f64 {
    entry
        .as_array()
        .and_then(|items| items.get(1))
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &Path, clock: Clock) -> SessionStore {
        SessionStore::new(dir, SESSION_TTL, clock)
    }

    #[test]
    fn a_new_token_looks_like_the_python_one() {
        let token = new_token();
        assert_eq!(token.len(), 43);
        assert!(!token.contains('='));
    }

    #[test]
    fn tokens_are_hashed_at_rest() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path(), Clock::frozen(1_000.0));
        let token = store.create("user:one", Some("a@b.com"));
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert!(!text.contains(&token));
        assert!(text.contains(&hash_token(&token)));
        assert_eq!(store.get_email(&token).as_deref(), Some("a@b.com"));
        assert_eq!(store.get_subject(&token).as_deref(), Some("user:one"));
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn an_expired_session_is_dropped_from_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Clock::frozen(1_000.0);
        let store = store(dir.path(), clock.clone());
        let token = store.create("user:one", None);
        clock.advance(SESSION_TTL + 1.0);
        assert_eq!(store.get_email(&token), None);
        assert!(store.is_empty());
    }

    #[test]
    fn the_ttl_slides_only_past_the_refresh_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Clock::frozen(1_000.0);
        let store = store(dir.path(), clock.clone());
        let token = store.create("user:one", Some("a@b.com"));

        clock.advance(SESSION_REFRESH_THRESHOLD - 1.0);
        store.get_email(&token);
        let before: OrderedMap =
            serde_json::from_str(&std::fs::read_to_string(store.path()).unwrap()).unwrap();
        assert_eq!(before.get(&hash_token(&token)).unwrap()[1], json!(1_000.0));

        clock.advance(2.0);
        assert_eq!(store.get_email(&token).as_deref(), Some("a@b.com"));
        let after: OrderedMap =
            serde_json::from_str(&std::fs::read_to_string(store.path()).unwrap()).unwrap();
        assert_eq!(
            after.get(&hash_token(&token)).unwrap()[1],
            json!(1_000.0 + SESSION_REFRESH_THRESHOLD + 1.0)
        );
    }

    #[test]
    fn a_pre_v4_file_is_rekeyed_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sessions.json");
        std::fs::write(
            &path,
            r#"{"raw-token-value":["user:one",1000.0,"a@b.com"]}"#,
        )
        .unwrap();
        let store = store(dir.path(), Clock::frozen(1_000.0));
        assert_eq!(
            store.get_email("raw-token-value").as_deref(),
            Some("a@b.com")
        );
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("raw-token-value"));
        assert!(text.contains(&hash_token("raw-token-value")));
    }

    #[test]
    fn short_legacy_rows_still_resolve() {
        let dir = tempfile::tempdir().unwrap();
        let key = hash_token("t1");
        std::fs::write(
            dir.path().join("sessions.json"),
            format!(r#"{{"{key}":["a@b.com"]}}"#),
        )
        .unwrap();
        let store = store(dir.path(), Clock::frozen(1_000.0));
        assert_eq!(store.get_email("t1").as_deref(), Some("a@b.com"));
        assert_eq!(store.get_subject("t1").as_deref(), Some("a@b.com"));

        let store = SessionStore::new(dir.path(), 0.0, Clock::frozen(10.0));
        assert_eq!(store.get_email("t1").as_deref(), Some("a@b.com"));

        let store = SessionStore::new(dir.path(), SESSION_TTL, Clock::frozen(SESSION_TTL * 3.0));
        assert_eq!(store.get_email("t1"), None);
    }

    #[test]
    fn an_empty_third_element_falls_back_to_the_subject() {
        let entry = json!(["user:one", 5.0, ""]);
        assert_eq!(entry_email(&entry).as_deref(), Some("user:one"));
        assert_eq!(entry_created_at(&entry), 5.0);
        assert_eq!(entry_subject(&json!([])), None);
        assert_eq!(entry_email(&json!("nope")), None);
        assert_eq!(entry_created_at(&json!(["x"])), 0.0);
    }

    #[test]
    fn invalidate_removes_the_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path(), Clock::frozen(1_000.0));
        let token = store.create("user:one", None);
        store.invalidate(&token);
        assert!(store.is_empty());
        store.invalidate("never-existed");
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), "{}");
    }

    #[test]
    fn an_unreadable_file_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sessions.json"), "not json").unwrap();
        assert!(store(dir.path(), Clock::frozen(1.0)).is_empty());
    }

    #[test]
    fn hashed_key_detection_rejects_the_wrong_shapes() {
        assert!(looks_hashed(&hash_token("x")));
        assert!(!looks_hashed("short"));
        assert!(!looks_hashed(&"A".repeat(64)));
        assert!(!looks_hashed(&"z".repeat(64)));
    }

    #[cfg(unix)]
    #[test]
    fn failed_persist_still_evicts_in_memory_and_returns_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let reloaded = store(dir.path(), Clock::frozen(1_000.0));
        let token = reloaded.create("user:one", Some("a@b.com"));
        let token2 = reloaded.create("user:two", Some("c@d.com"));
        let _ = reloaded.persist(false);
        let orig = std::fs::metadata(dir.path()).unwrap().permissions().mode();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();
        let inv_err = reloaded.try_invalidate(&token);
        let rev_err = reloaded.try_revoke_for_email("c@d.com");
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(orig)).unwrap();
        assert!(inv_err.is_err());
        assert!(rev_err.is_err());
        assert!(reloaded.get_email(&token).is_none());
        assert!(reloaded.get_email(&token2).is_none());
    }
}
