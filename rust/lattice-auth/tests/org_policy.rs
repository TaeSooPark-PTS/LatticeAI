//! The signed policy of an organization, from its file to the limits of the process.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use lattice_auth::org::{OrgDesk, OrgError, OrgKey, OrgPolicy, SignedPolicy, Standing};
use lattice_base::runtime::org_limits;
use lattice_plugin_api::signature::Ed25519Signer;
use serde_json::json;

const FILE: &str = "org_policy.json";

/// The limits belong to the whole process, so these tests take turns.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    let turn = TURN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    org_limits::enforce(org_limits::OrgLimits::default());
    turn
}

fn signer(seed: u8) -> Ed25519Signer {
    Ed25519Signer::from_seed(&[seed; 32])
}

fn key(seed: u8) -> OrgKey {
    OrgKey::from(("corp", &signer(seed) as _))
}

fn policy(sequence: u64, more: serde_json::Value) -> OrgPolicy {
    let mut policy = json!({
        "format": 1,
        "organization_id": "corp",
        "sequence": sequence,
        "issued_at": 1_790_000_000,
    });
    for (name, value) in more.as_object().unwrap() {
        policy[name] = value.clone();
    }
    serde_json::from_value(policy).unwrap()
}

fn signed(seed: u8, sequence: u64, more: serde_json::Value) -> SignedPolicy {
    SignedPolicy::sign(&policy(sequence, more), &signer(seed)).unwrap()
}

fn desk(folder: &Path) -> OrgDesk {
    OrgDesk::with_key(folder, None)
}

#[test]
fn only_the_key_of_the_organization_changes_or_ends_its_policy() {
    let _turn = turn();
    let folder = tempfile::tempdir().unwrap();
    let desk = desk(folder.path());
    let first = signed(1, 5, json!({"cloud_models": false}));
    assert_eq!(desk.accept(&first, None, None), Err(OrgError::KeyNeeded));
    assert!(org_limits::current().cloud_models);
    desk.accept(&first, Some(&key(1)), Some("ann@corp.example"))
        .unwrap();
    assert!(!org_limits::current().cloud_models);

    let theirs = signed(2, 9, json!({"release": true}));
    assert_eq!(
        desk.accept(&theirs, None, None),
        Err(OrgError::BadSignature)
    );
    assert_eq!(
        desk.accept(&theirs, Some(&key(2)), None),
        Err(OrgError::HeldByAnother)
    );
    let mut altered = signed(1, 9, json!({"release": true}));
    altered.payload = theirs.payload.replace('A', "B");
    assert_eq!(
        desk.accept(&altered, None, None),
        Err(OrgError::BadSignature)
    );
    for old in [4, 5] {
        assert_eq!(
            desk.accept(&signed(1, old, json!({})), None, None),
            Err(OrgError::Older {
                sequence: old,
                held: 5
            })
        );
    }
    assert!(!org_limits::current().cloud_models);

    let release = signed(1, 6, json!({"release": true}));
    assert_eq!(desk.accept(&release, None, None), Ok(Standing::Free));
    assert!(org_limits::current().cloud_models);
    assert!(matches!(
        desk.accept(&first, Some(&key(1)), None),
        Err(OrgError::Older { .. })
    ));
    desk.accept(&signed(2, 1, json!({})), Some(&key(2)), None)
        .unwrap();
}

#[test]
fn a_restart_keeps_the_policy_and_a_damaged_one_closes_everything() {
    let _turn = turn();
    let folder = tempfile::tempdir().unwrap();
    desk(folder.path())
        .accept(
            &signed(1, 1, json!({"models": ["qwen*"]})),
            Some(&key(1)),
            None,
        )
        .unwrap();
    org_limits::enforce(org_limits::OrgLimits::default());
    let again = desk(folder.path());
    assert!(matches!(again.standing(), Standing::Managed(_)));
    assert!(!org_limits::current().allows_model("gpt-5"));

    let path = folder.path().join(FILE);
    let text = std::fs::read_to_string(&path).unwrap();
    let mut stored: serde_json::Value = serde_json::from_str(&text).unwrap();
    stored["signed"]["signature"] = json!("AAAA");
    std::fs::write(&path, stored.to_string()).unwrap();
    let broken = desk(folder.path());
    assert!(matches!(broken.standing(), Standing::Broken(_)));
    let limits = org_limits::current();
    assert!(!limits.cloud_models && !limits.outside_network && !limits.allows_model("qwen3"));
    broken
        .accept(&signed(1, 2, json!({})), None, None)
        .expect("the organization can repair its machine");
    assert!(org_limits::current().allows_model("anything"));
}

#[test]
fn a_running_process_puts_back_a_file_that_was_taken_away() {
    let _turn = turn();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(FILE);
    let desk = desk(folder.path());
    desk.accept(
        &signed(1, 1, json!({"cloud_models": false})),
        Some(&key(1)),
        None,
    )
    .unwrap();
    let old = std::fs::read(&path).unwrap();
    desk.accept(&signed(1, 2, json!({"cloud_models": false})), None, None)
        .unwrap();
    let new = std::fs::read(&path).unwrap();
    for change in [None, Some(&b"{}"[..]), Some(&old[..])] {
        match change {
            None => std::fs::remove_file(&path).unwrap(),
            Some(bytes) => std::fs::write(&path, bytes).unwrap(),
        }
        desk.refresh();
        assert_eq!(std::fs::read(&path).unwrap(), new);
        assert!(!org_limits::current().cloud_models);
    }
    let other = tempfile::tempdir().unwrap();
    OrgDesk::with_key(other.path(), None)
        .accept(
            &signed(1, 3, json!({"outside_network": false})),
            Some(&key(1)),
            None,
        )
        .unwrap();
    std::fs::copy(other.path().join(FILE), &path).unwrap();
    desk.refresh();
    assert_eq!(desk.policy().unwrap().sequence, 3);
}

#[test]
fn a_key_set_for_the_machine_decides_who_may_enroll_it() {
    let _turn = turn();
    let folder = tempfile::tempdir().unwrap();
    let desk = OrgDesk::with_key(folder.path(), Some(Ok(key(1))));
    assert!(matches!(desk.standing(), Standing::Broken(_)));
    assert!(!org_limits::current().outside_network);
    let other = signed(2, 1, json!({}));
    assert_eq!(
        desk.accept(&other, Some(&key(2)), None),
        Err(OrgError::HeldByAnother)
    );
    desk.accept(&signed(1, 1, json!({})), None, None).unwrap();
    assert!(org_limits::current().outside_network);

    let elsewhere = OrgDesk::with_key(folder.path(), Some(Ok(key(2))));
    assert!(matches!(elsewhere.standing(), Standing::Broken(_)));
}

#[test]
fn an_unknown_word_in_a_policy_is_refused_instead_of_ignored() {
    let _turn = turn();
    let folder = tempfile::tempdir().unwrap();
    let mut text = serde_json::to_value(policy(1, json!({}))).unwrap();
    text["clowd_models"] = json!(false);
    let payload = text.to_string();
    let message = [b"lattice-org-policy/1\n", payload.as_bytes()].concat();
    use base64::Engine as _;
    use lattice_plugin_api::signature::Signer as _;
    let encode = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let signed = SignedPolicy {
        payload: encode(payload.as_bytes()),
        signature: encode(&signer(1).sign(&message).unwrap()),
    };
    let refused = desk(folder.path()).accept(&signed, Some(&key(1)), None);
    assert!(
        matches!(refused, Err(OrgError::Malformed(_))),
        "{refused:?}"
    );
}
