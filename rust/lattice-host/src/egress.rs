//! The way out of this machine for the whole process.
//!
//! [`install`] gives every client the one outbound proxy: each request is in the audit chain
//! before it is sent, connections belong to `lattice-egressd`, and a new policy epoch closes them.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use lattice_auth::audit::record_in_chain;
use lattice_auth::AuditRisk;
use lattice_base::runtime::epoch;
use lattice_egress::credentials::Vault;
use lattice_egress::egressd::{EgressdProgram, ProgramPin};
use lattice_egress::permit::{PermitDesk, PolicyChange};
use lattice_egress::proxy::{self, EgressEvent, EgressJournal, JournalError, OutboundProxy};
use serde_json::Value;

const PROGRAM: &str = "lattice-egressd";

/// Which process holds the connections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// `lattice-egressd` at this path.
    Daemon(PathBuf),
    /// This process, because there is no daemon that belongs to it.
    Direct,
}

/// Writes every request into the audit chain and answers only once it is stored.
#[derive(Debug)]
struct AuditJournal {
    data_dir: PathBuf,
}

impl EgressJournal for AuditJournal {
    fn record(&self, event: &EgressEvent) -> Result<(), JournalError> {
        let mut fields = event.fields();
        let kind = match fields.remove("event_type") {
            Some(Value::String(kind)) => kind,
            _ => return Err(JournalError("the event has no type".into())),
        };
        record_in_chain(&self.data_dir, &kind, fields, AuditRisk::High)
            .map(|_| ())
            .map_err(|error| JournalError(error.to_string()))
    }
}

/// The daemon beside this program, when it is the one this program was built with.
fn program() -> Option<EgressdProgram> {
    let name = format!("{PROGRAM}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::current_exe().ok()?.parent()?.join(name);
    let pin = match ProgramPin::built_in() {
        Some(pin) => pin,
        // WHY: a debug build has no digest of its daemon, because cargo builds both in any order.
        None if cfg!(debug_assertions) => ProgramPin::of_file(&path).ok()?,
        None => return None,
    };
    path.is_file().then_some(EgressdProgram { path, pin })
}

/// [`install`] for the data directory of the application.
pub fn start() -> Result<Route, String> {
    install(&lattice_base::paths::data_dir())
}

/// Makes the outbound proxy of this process. Call it on the runtime, before the first request.
///
/// A second call changes nothing, since a proxy is never replaced.
pub fn install(data_dir: &Path) -> Result<Route, String> {
    let desk = PermitDesk::new(epoch::policy()).map_err(|error| error.to_string())?;
    if lattice_egress::offline() {
        desk.apply(PolicyChange::LocalOnly(true));
    }
    let (desk, vault) = (Arc::new(desk), Arc::new(Vault::default()));
    let journal: Arc<dyn EgressJournal> = Arc::new(AuditJournal {
        data_dir: data_dir.to_path_buf(),
    });
    let (proxy, route) = match program() {
        Some(program) => {
            let route = Route::Daemon(program.path.clone());
            let proxy = OutboundProxy::through_daemon(program, desk, vault, journal);
            (proxy, route)
        }
        None => (OutboundProxy::direct(desk, vault, journal), Route::Direct),
    };
    let proxy = Arc::new(proxy);
    if proxy::install(Arc::clone(&proxy)).is_ok() {
        follow_policy(proxy)?;
    }
    Ok(route)
}

/// Ends all permits with every new policy epoch, before the change of policy returns.
fn follow_policy(proxy: Arc<OutboundProxy>) -> Result<(), String> {
    let runtime = tokio::runtime::Handle::try_current().map_err(|error| error.to_string())?;
    epoch::on_policy_change(move |epoch| {
        let proxy = Arc::clone(&proxy);
        let mut closing: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(async move {
            if let Some(done) = proxy.apply(PolicyChange::Epoch(epoch)).await {
                let (closed, recorded) = (done.disclosed.len(), done.recorded);
                tracing::info!(epoch, closed, recorded, "outbound permits withdrawn");
            }
        });
        // WHY: the first step withdraws the permits, and must not wait for a free worker thread.
        let entered = runtime.enter();
        let first = closing
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        drop(entered);
        if first == Poll::Pending {
            runtime.spawn(closing);
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_auth::audit_sqlite::{query_recent_events, sqlite_path, verify_audit_chain};
    use lattice_egress::proxy::EgressAction;

    fn event() -> EgressEvent {
        EgressEvent {
            action: EgressAction::Send,
            purpose: "model provider",
            origin: "https://api.example.com".into(),
            method: "POST".into(),
            permit: Some(3),
            policy_epoch: 1,
            bytes: 120,
            redactions: 0,
            detail: String::new(),
        }
    }

    #[test]
    fn a_request_is_in_the_audit_chain_before_it_may_leave() {
        let dir = tempfile::tempdir().expect("dir");
        let journal = AuditJournal {
            data_dir: dir.path().to_path_buf(),
        };
        journal.record(&event()).expect("stored");
        let stored = query_recent_events(dir.path(), 10, None).expect("events");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0]["event_type"], "egress_send");
        assert_eq!(stored[0]["origin"], "https://api.example.com");
        assert!(verify_audit_chain(dir.path()).expect("chain").is_intact());
    }

    #[test]
    fn a_request_is_refused_when_the_chain_cannot_be_written() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::create_dir(sqlite_path(dir.path())).expect("blocker");
        let journal = AuditJournal {
            data_dir: dir.path().to_path_buf(),
        };
        assert!(journal.record(&event()).is_err());
    }
}
