use std::path::Path;

use super::*;

fn headers(identity: &DeviceIdentity, timestamp: u64, nonce: &str, body: &[u8]) -> HeaderMap {
    let timestamp = timestamp.to_string();
    let signature = identity.sign(&signing_payload(body, &timestamp, nonce));
    let mut headers = HeaderMap::new();
    for (name, value) in [
        (HEADER_DEVICE, identity.public_key_b64()),
        (HEADER_TIMESTAMP, timestamp),
        (HEADER_NONCE, nonce.to_owned()),
        (HEADER_SIGNATURE, signature),
    ] {
        headers.insert(name, value.parse().unwrap());
    }
    headers
}

fn pair(registry: &PeerRegistry, dir: &Path, name: &str) -> DeviceIdentity {
    let identity = DeviceIdentity::load_or_create(&dir.join(name));
    registry
        .add_peer(name, "http://127.0.0.1:80", &identity.public_key_b64())
        .unwrap();
    identity
}

#[test]
fn verification_precedes_replay_accounting_and_is_scoped_to_the_peer() {
    let dir = tempfile::tempdir().unwrap();
    let registry = PeerRegistry::open(dir.path().join("peers.json"));
    let first = pair(&registry, dir.path(), "first");
    let second = pair(&registry, dir.path(), "second");
    let unpaired = DeviceIdentity::load_or_create(&dir.path().join("unpaired"));
    let request = headers(&first, 1300, "same", b"valid payload");
    assert!(registry
        .verify_peer_request_at(&request, b"wrong payload", 1000)
        .is_err());
    assert!(registry
        .verify_peer_request_at(&request, b"valid payload", 999)
        .is_err());
    assert!(registry
        .verify_peer_request_at(&headers(&unpaired, 1000, "same", b""), b"", 1000)
        .is_err());
    assert!(registry
        .verify_peer_request_at(
            &headers(&first, 1000, &"a".repeat(MAX_NONCE_BYTES + 1), b""),
            b"",
            1000
        )
        .is_err());
    assert!(registry.seen_nonces.lock().unwrap().is_empty());
    assert!(registry
        .verify_peer_request_at(&request, b"valid payload", 1000)
        .is_ok());
    assert!(registry
        .verify_peer_request_at(&headers(&second, 1000, "same", b""), b"", 1000)
        .is_ok());
    assert_eq!(
        registry
            .verify_peer_request_at(&request, b"valid payload", 1600)
            .unwrap_err(),
        "replayed nonce"
    );
    assert!(registry
        .verify_peer_request_at(&headers(&first, 1601, "same", b""), b"", 1601)
        .is_ok());
    assert_eq!(registry.seen_nonces.lock().unwrap().len(), 1);
}

#[test]
fn replay_admission_is_atomic_under_concurrency() {
    let dir = tempfile::tempdir().unwrap();
    let registry = PeerRegistry::open(dir.path().join("peers.json"));
    let identity = pair(&registry, dir.path(), "peer");
    let request = headers(&identity, 1000, "concurrent", b"");
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let results: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    registry.verify_peer_request_at(&request, b"", 1000).is_ok()
                })
            })
            .collect();
        let accepted = results
            .into_iter()
            .map(|result| result.join().unwrap())
            .filter(|accepted| *accepted)
            .count();
        assert_eq!(accepted, 1);
    });
}

#[test]
fn full_replay_caches_fail_closed_until_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let registry = PeerRegistry::open(dir.path().join("peers.json"));
    let first = pair(&registry, dir.path(), "first");
    let second = pair(&registry, dir.path(), "second");
    let key = first.public_key_b64();
    {
        let mut seen = registry.seen_nonces.lock().unwrap();
        for n in 0..MAX_PEER_NONCES {
            seen.insert((key.clone(), n.to_string()), 1000);
        }
    }
    assert!(registry
        .verify_peer_request_at(&headers(&first, 1000, "overflow", b""), b"", 1000)
        .is_err());
    let request = headers(&second, 1000, "room", b"");
    assert!(registry.verify_peer_request_at(&request, b"", 1000).is_ok());
    {
        let mut seen = registry.seen_nonces.lock().unwrap();
        for n in seen.len()..MAX_GLOBAL_NONCES {
            seen.insert((format!("peer-{n}"), "capped".into()), 1000);
        }
    }
    assert!(registry
        .verify_peer_request_at(&headers(&second, 1000, "overflow", b""), b"", 1000)
        .is_err());
    assert!(registry
        .verify_peer_request_at(&headers(&second, 1000, "overflow", b""), b"", 1001)
        .is_ok());
    assert_eq!(registry.seen_nonces.lock().unwrap().len(), 2);
}

#[test]
fn failed_unpair_keeps_the_device_and_unreadable_registries_cannot_be_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("peers.json");
    let mut registry = PeerRegistry::open(path.clone());
    let first = pair(&registry, dir.path(), "one");
    let original = std::fs::read(&path).unwrap();
    let id = registry.list().unwrap()[0]
        .get("id")
        .unwrap()
        .as_str()
        .unwrap()
        .to_string();
    registry.write = |_, _| Err(std::io::ErrorKind::PermissionDenied.into());
    assert!(registry.remove_peer(&id).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert!(registry.get(&id).unwrap().is_some());
    registry.write = lattice_auth::atomic::try_write_text;
    std::fs::write(&path, "[").unwrap();
    assert!(matches!(
        registry.add_peer("one", "https://one.test", &first.public_key_b64()),
        Err(PairError::Storage(_))
    ));
    assert_eq!(std::fs::read_to_string(path).unwrap(), "[");
}
