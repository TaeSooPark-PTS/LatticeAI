use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use lattice_agent::kernel::multi_agent_runner::{MultiAgentRunView, MultiAgentRunner};
use lattice_agent::tools::sandbox::is_shared_workspace_id;
use lattice_auth::{Identity, WorkspaceResolver};

pub const MAX_RETAINED_RUNS: usize = 64;
pub const MAX_ACTIVE_RUNS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOwner {
    pub email: String,
    pub workspace_id: String,
    pub shared: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunAccess {
    Read,
    Control,
}

#[derive(Clone, Default)]
pub struct RunAccessPolicy {
    resolver: Option<Arc<dyn WorkspaceResolver>>,
}

impl RunAccessPolicy {
    pub fn new(resolver: Option<Arc<dyn WorkspaceResolver>>) -> Self {
        Self { resolver }
    }

    pub(super) fn member(&self, identity: &Identity, workspace_id: &str, write: bool) -> bool {
        let Some(resolver) = self.resolver.as_ref() else {
            return false;
        };
        let email = identity.email.trim();
        let user = (!email.is_empty()).then_some(email);
        let resolved = if write {
            resolver.resolve_write_scope(Some(workspace_id), user)
        } else {
            resolver.resolve_read_scope(Some(workspace_id), user)
        };
        matches!(resolved, Ok(Some(ref granted)) if granted == workspace_id)
    }

    pub fn authorize_create(&self, identity: &Identity, workspace_id: &str) -> Option<RunOwner> {
        let workspace_id = workspace_id.trim();
        let shared = is_shared_workspace_id(Some(workspace_id));
        if shared && !self.member(identity, workspace_id, true) {
            return None;
        }
        Some(RunOwner {
            email: identity.email.trim().to_string(),
            workspace_id: if shared {
                workspace_id.to_string()
            } else {
                "personal".to_string()
            },
            shared,
        })
    }

    pub fn allows(&self, identity: &Identity, owner: &RunOwner, access: RunAccess) -> bool {
        let is_owner = identity.email.trim() == owner.email;
        if !owner.shared {
            return is_owner;
        }
        match access {
            RunAccess::Read => self.member(identity, &owner.workspace_id, false),
            RunAccess::Control => {
                (is_owner && self.member(identity, &owner.workspace_id, false))
                    || self.member(identity, &owner.workspace_id, true)
            }
        }
    }
}

#[derive(Clone)]
struct Entry {
    owner: RunOwner,
    runner: Arc<MultiAgentRunner>,
}

#[derive(Default)]
struct Inner {
    entries: VecDeque<Entry>,
    seq: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertError {
    Duplicate,
    TooManyActive,
}

pub enum Lookup {
    Found(Arc<MultiAgentRunner>, RunOwner),
    Forbidden,
    Missing,
}

#[derive(Default)]
pub struct MultiAgentRegistry {
    inner: Mutex<Inner>,
}

fn random_suffix() -> String {
    let mut bytes = [0u8; 4];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or_default();
        bytes = nanos.to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl MultiAgentRegistry {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn entries(&self) -> Vec<Entry> {
        self.lock().entries.iter().cloned().collect()
    }

    pub fn next_id(&self) -> String {
        let mut inner = self.lock();
        inner.seq += 1;
        format!("ma-{:06}-{}", inner.seq, random_suffix())
    }

    pub fn insert(
        &self,
        owner: RunOwner,
        runner: Arc<MultiAgentRunner>,
        identity: &Identity,
        policy: &RunAccessPolicy,
    ) -> Result<(), InsertError> {
        let run_id = runner.run_id().to_string();
        let mut inner = self.lock();
        let visible_duplicate = inner
            .entries
            .iter()
            .filter(|entry| entry.runner.run_id() == run_id)
            .any(|entry| policy.allows(identity, &entry.owner, RunAccess::Read));
        if visible_duplicate {
            return Err(InsertError::Duplicate);
        }
        let active = inner
            .entries
            .iter()
            .filter(|entry| !entry.runner.is_finished())
            .count();
        if active >= MAX_ACTIVE_RUNS {
            return Err(InsertError::TooManyActive);
        }
        inner.entries.push_back(Entry { owner, runner });
        while inner.entries.len() > MAX_RETAINED_RUNS {
            let Some(oldest_finished) = inner
                .entries
                .iter()
                .position(|entry| entry.runner.is_finished())
            else {
                break;
            };
            inner.entries.remove(oldest_finished);
        }
        Ok(())
    }

    pub fn find(
        &self,
        run_id: &str,
        identity: &Identity,
        policy: &RunAccessPolicy,
        access: RunAccess,
    ) -> Lookup {
        let mut readable = false;
        for entry in self
            .entries()
            .into_iter()
            .rev()
            .filter(|entry| entry.runner.run_id() == run_id)
        {
            if policy.allows(identity, &entry.owner, access) {
                return Lookup::Found(entry.runner, entry.owner);
            }
            if access != RunAccess::Read && policy.allows(identity, &entry.owner, RunAccess::Read) {
                readable = true;
            }
        }
        if readable {
            Lookup::Forbidden
        } else {
            Lookup::Missing
        }
    }

    pub fn list(&self, identity: &Identity, policy: &RunAccessPolicy) -> Vec<MultiAgentRunView> {
        self.entries()
            .into_iter()
            .rev()
            .filter(|entry| policy.allows(identity, &entry.owner, RunAccess::Read))
            .map(|entry| entry.runner.snapshot())
            .collect()
    }

    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_agent::kernel::multi_agent_runner::MultiAgentRunConfig;

    struct Members(Vec<(&'static str, &'static str, bool)>);

    impl WorkspaceResolver for Members {
        fn resolve_read_scope(
            &self,
            requested: Option<&str>,
            user: Option<&str>,
        ) -> Result<Option<String>, String> {
            let ws = requested.unwrap_or_default();
            self.0
                .iter()
                .any(|(u, w, _)| Some(*u) == user && *w == ws)
                .then(|| Some(ws.to_string()))
                .ok_or_else(|| "denied".to_string())
        }

        fn resolve_write_scope(
            &self,
            requested: Option<&str>,
            user: Option<&str>,
        ) -> Result<Option<String>, String> {
            let ws = requested.unwrap_or_default();
            self.0
                .iter()
                .any(|(u, w, write)| Some(*u) == user && *w == ws && *write)
                .then(|| Some(ws.to_string()))
                .ok_or_else(|| "denied".to_string())
        }
    }

    fn who(email: &str) -> Identity {
        Identity {
            email: email.into(),
            role: "user".into(),
        }
    }

    fn policy() -> RunAccessPolicy {
        RunAccessPolicy::new(Some(Arc::new(Members(vec![
            ("alice@x", "org", true),
            ("carol@x", "org", false),
        ]))))
    }

    fn runner(id: &str) -> Arc<MultiAgentRunner> {
        Arc::new(MultiAgentRunner::new(MultiAgentRunConfig::new(
            id, "goal", "personal",
        )))
    }

    #[test]
    fn personal_runs_are_owner_only_and_shared_runs_follow_membership() {
        let policy = policy();
        let alice = who("alice@x");
        let carol = who("carol@x");
        let bob = who("bob@y");
        let personal = policy.authorize_create(&alice, "personal").expect("own");
        assert!(policy.allows(&alice, &personal, RunAccess::Control));
        assert!(!policy.allows(&carol, &personal, RunAccess::Read));

        let shared = policy.authorize_create(&alice, "org").expect("member");
        assert!(policy.allows(&carol, &shared, RunAccess::Read));
        assert!(!policy.allows(&carol, &shared, RunAccess::Control));
        assert!(!policy.allows(&bob, &shared, RunAccess::Read));
        assert!(policy.authorize_create(&carol, "org").is_none());
        assert!(policy.authorize_create(&bob, "org").is_none());
        assert!(RunAccessPolicy::default()
            .authorize_create(&alice, "org")
            .is_none());
    }

    #[test]
    fn eviction_keeps_active_runs_and_lookups_hide_foreign_runs() {
        let policy = policy();
        let alice = who("alice@x");
        let bob = who("bob@y");
        let registry = MultiAgentRegistry::default();
        let first = runner("ma-first");
        let owner = policy.authorize_create(&alice, "personal").expect("own");
        registry
            .insert(owner.clone(), Arc::clone(&first), &alice, &policy)
            .expect("insert");
        for i in 0..(MAX_RETAINED_RUNS + 5) {
            registry
                .insert(owner.clone(), runner(&format!("ma-{i}")), &alice, &policy)
                .expect("insert");
        }
        assert!(matches!(
            registry.find("ma-first", &alice, &policy, RunAccess::Control),
            Lookup::Found(..)
        ));
        assert!(matches!(
            registry.find("ma-first", &bob, &policy, RunAccess::Control),
            Lookup::Missing
        ));
        assert!(registry.list(&bob, &policy).is_empty());
        assert_eq!(
            registry.insert(owner, runner("ma-first"), &alice, &policy),
            Err(InsertError::Duplicate)
        );
        let bob_owner = policy.authorize_create(&bob, "personal").expect("own");
        registry
            .insert(bob_owner, runner("ma-first"), &bob, &policy)
            .expect("a foreign id does not collide");
        assert!(registry.len() > MAX_RETAINED_RUNS);
        assert!(!registry.is_empty());
    }
}
