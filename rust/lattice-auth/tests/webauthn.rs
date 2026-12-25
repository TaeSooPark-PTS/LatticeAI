#[path = "common/security_key.rs"]
mod security_key;

use lattice_auth::webauthn::{register, verify, Assertion, Expected, WebauthnError};
use security_key::{encoded, SecurityKey};

const ORIGIN: &str = "http://localhost:4825";
const CHALLENGE: &[u8] = b"thirty-two bytes that nobody had";

fn expected() -> Expected<'static> {
    Expected {
        challenge: CHALLENGE,
        origin: ORIGIN,
        rp_id: "localhost",
    }
}

#[test]
fn a_registered_key_can_approve_once_per_question() {
    for mut key in [
        SecurityKey::new(ORIGIN, "localhost"),
        SecurityKey::ed25519(ORIGIN, "localhost"),
    ] {
        let (client_data, attestation) = key.make(&encoded(CHALLENGE));
        let known = register(&client_data, &attestation, &expected()).unwrap();
        assert_eq!(known.id, key.name());
        assert_eq!(known.counter, 0);

        let answer = key.approve(&encoded(CHALLENGE));
        assert_eq!(verify(&answer, &expected(), &known.public_key, 0), Ok(1));
        assert_eq!(
            verify(&answer, &expected(), &known.public_key, 1),
            Err(WebauthnError::Cloned)
        );
        let other = Expected {
            challenge: b"another question",
            ..expected()
        };
        assert_eq!(
            verify(&answer, &other, &known.public_key, 0),
            Err(WebauthnError::OtherChallenge)
        );
    }
}

#[test]
fn an_answer_of_another_key_site_or_kind_is_refused() {
    let mut key = SecurityKey::new(ORIGIN, "localhost");
    let (client_data, attestation) = key.make(&encoded(CHALLENGE));
    let known = register(&client_data, &attestation, &expected()).unwrap();
    let check = |answer: Assertion| verify(&answer, &expected(), &known.public_key, 0);

    let mut stranger = SecurityKey::new(ORIGIN, "localhost");
    assert_eq!(
        check(stranger.approve(&encoded(CHALLENGE))),
        Err(WebauthnError::WrongSignature)
    );

    let mut mixed = key.approve(&encoded(CHALLENGE));
    mixed.client_data = client_data;
    assert_eq!(check(mixed), Err(WebauthnError::OtherChallenge));

    key.origin = "https://evil.example".into();
    assert_eq!(
        check(key.approve(&encoded(CHALLENGE))),
        Err(WebauthnError::OtherSite)
    );
    key.origin = ORIGIN.into();
    key.rp_id = "evil.example".into();
    assert_eq!(
        check(key.approve(&encoded(CHALLENGE))),
        Err(WebauthnError::OtherSite)
    );
    key.rp_id = "localhost".into();
    key.flags = 0x01;
    assert_eq!(
        check(key.approve(&encoded(CHALLENGE))),
        Err(WebauthnError::NotVerified)
    );
}

#[test]
fn damaged_answers_are_errors() {
    let key = SecurityKey::new(ORIGIN, "localhost");
    let (client_data, attestation) = key.make(&encoded(CHALLENGE));
    for cut in (1..attestation.len()).step_by(7) {
        assert!(register(&client_data, &attestation[..cut], &expected()).is_err());
    }
    assert!(register("%%%", &attestation, &expected()).is_err());
    assert!(register(&client_data, &"A".repeat(100_000), &expected()).is_err());
}
