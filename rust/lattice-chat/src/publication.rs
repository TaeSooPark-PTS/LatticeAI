mod claims;
mod deps;
mod gate;

pub use claims::ClaimBuffer;
pub use deps::ContextDeps;
pub use gate::{
    PublicationGate, PublicationGuard, PublicationPermit, RevocationReceipt, Revoked, ScopeSlot,
    DRAIN_LIMIT,
};

/// How generated text reaches a reader, from least to most restrictive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum PublicationMode {
    /// Tokens are published as they arrive. Sentences with numbers are published whole.
    #[default]
    TokenStreaming,
    /// Whole sentences are checked, then published.
    ClaimBuffered,
    /// The complete answer is checked, then published.
    FullBuffered,
    /// Text is never published.
    NoPublication,
}

impl PublicationMode {
    /// The default for a turn. Only a cloud turn without workspace or graph context streams tokens.
    pub fn for_turn(in_workspace: bool, local_only: bool, uses_context: bool) -> Self {
        if in_workspace || local_only || uses_context {
            Self::ClaimBuffered
        } else {
            Self::TokenStreaming
        }
    }

    #[must_use]
    pub fn at_least(self, floor: Self) -> Self {
        self.max(floor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn slots_do_not_share_a_cache_line() {
        assert_eq!(std::mem::align_of::<ScopeSlot>(), 64);
        assert_eq!(std::mem::size_of::<ScopeSlot>(), 64);
    }

    #[test]
    fn a_revocation_ends_old_permits_and_only_those_of_its_scope() {
        let gate = PublicationGate::default();
        let scopes = ["workspace:a".to_string(), "user:u".to_string()];
        let old = gate.permit(&scopes).unwrap();
        let other = gate.permit(&["workspace:b".to_string()]).unwrap();
        assert!(old.check().is_ok());
        assert!(gate.revoke("user:u").drained);
        assert_eq!(old.check(), Err(Revoked::Scope));
        assert!(other.check().is_ok());
        assert!(gate.permit(&scopes).unwrap().check().is_ok());
        assert!(gate.revoke_all());
        assert_eq!(other.check(), Err(Revoked::Scope));
    }

    #[test]
    fn a_closed_scope_issues_nothing_and_reopening_does_not_revive_old_permits() {
        let gate = PublicationGate::default();
        let scope = PublicationGate::workspace_scope(None);
        assert_eq!(scope, "workspace:personal");
        let old = gate.permit(std::slice::from_ref(&scope)).unwrap();
        gate.close(&scope);
        gate.revoke(&scope);
        assert!(gate.permit(std::slice::from_ref(&scope)).is_err());
        gate.reopen(&scope);
        assert!(old.check().is_err());
        assert!(gate.permit(&[scope]).unwrap().check().is_ok());
    }

    #[test]
    fn a_refused_entry_leaves_nothing_in_flight() {
        let gate = PublicationGate::default();
        let scopes = ["a".to_string(), "b".to_string()];
        let permit = gate.permit(&scopes).unwrap();
        gate.revoke("b");
        assert!(permit.enter().is_err());
        assert!(gate.revoke("a").drained);
        assert!(gate.revoke("b").drained);
    }

    #[test]
    fn a_stuck_publisher_is_reported_and_cannot_block_a_revocation() {
        let gate = PublicationGate::default();
        let permit = gate.permit(&["a".to_string()]).unwrap();
        let guard = permit.enter().unwrap();
        assert!(!gate.revoke("a").drained);
        drop(guard);
        assert!(gate.revoke("a").drained);
    }

    #[test]
    fn unheld_open_scopes_are_forgotten_but_closed_ones_are_not() {
        let gate = PublicationGate::default();
        gate.close("closed");
        for index in 0..gate::PRUNE_ABOVE + 8 {
            gate.revoke(&format!("s{index}"));
        }
        assert!(gate.slots().len() < gate::PRUNE_ABOVE);
        assert!(gate.permit(&["closed".to_string()]).is_err());
    }

    #[test]
    fn nothing_is_published_after_a_drained_revocation() {
        for _ in 0..200 {
            let gate = Arc::new(PublicationGate::default());
            let revoked = Arc::new(AtomicBool::new(false));
            let scopes = ["w".to_string(), "u".to_string()];
            let publishers: Vec<_> = (0..4)
                .map(|_| {
                    let permit = gate.permit(&scopes).unwrap();
                    let revoked = Arc::clone(&revoked);
                    std::thread::spawn(move || {
                        while let Ok(_guard) = permit.enter() {
                            assert!(
                                !revoked.load(Ordering::SeqCst),
                                "published after revocation"
                            );
                        }
                    })
                })
                .collect();
            std::thread::yield_now();
            if gate.revoke("u").drained {
                revoked.store(true, Ordering::SeqCst);
            }
            for publisher in publishers {
                publisher.join().unwrap();
            }
        }
    }

    #[test]
    fn modes_only_get_stricter() {
        use PublicationMode::*;
        assert_eq!(PublicationMode::for_turn(true, false, false), ClaimBuffered);
        assert_eq!(PublicationMode::for_turn(false, true, false), ClaimBuffered);
        assert_eq!(PublicationMode::for_turn(false, false, true), ClaimBuffered);
        assert_eq!(
            PublicationMode::for_turn(false, false, false),
            TokenStreaming
        );
        assert_eq!(ClaimBuffered.at_least(TokenStreaming), ClaimBuffered);
        assert_eq!(ClaimBuffered.at_least(NoPublication), NoPublication);
    }
}
