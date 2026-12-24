use super::*;

fn event(detail: &str) -> EgressEvent {
    EgressEvent {
        action: EgressAction::Send,
        purpose: "web fetch",
        origin: "https://a.example".to_owned(),
        method: "GET".to_owned(),
        permit: Some(1),
        policy_epoch: 3,
        bytes: 10,
        redactions: 0,
        detail: detail.to_owned(),
    }
}

#[test]
fn a_changed_or_missing_record_breaks_the_chain() {
    let journal = ChainJournal::default();
    for detail in ["one", "two", "three"] {
        journal.record(&event(detail)).expect("record");
    }
    let links = journal.links();
    assert!(ChainJournal::follows(&links));
    let mut changed = links.clone();
    changed[1].event.bytes = 9;
    assert!(!ChainJournal::follows(&changed));
    let mut missing = links.clone();
    missing.remove(1);
    assert!(!ChainJournal::follows(&missing));
    let mut swapped = links;
    swapped.swap(0, 1);
    assert!(!ChainJournal::follows(&swapped));
}

#[test]
fn a_full_journal_drops_its_oldest_record_and_keeps_the_chain() {
    let journal = ChainJournal::keeping(2);
    for detail in ["one", "two", "three"] {
        journal.record(&event(detail)).expect("record");
    }
    let links = journal.links();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].sequence, 1);
    assert!(ChainJournal::follows(&links));
}

#[test]
fn an_event_names_its_audit_type_and_tier() {
    let fields = event("").fields();
    assert_eq!(fields["event_type"], "egress_send");
    assert_eq!(fields["action_tier"], "A3");
    assert_eq!(fields["policy_epoch"], 3);
}
