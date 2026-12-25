use crate::home::{Home, Running};
use crate::security_key::{encoded, SecurityKey};
use axum::http::Method;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SECRET: [u8; 32] = [7; 32];

/// A browser that shows the application at `localhost`.
struct Browser<'a> {
    running: &'a Running,
    origin: String,
}

impl<'a> Browser<'a> {
    fn new(running: &'a Running) -> Self {
        let origin = running.base.replace("127.0.0.1", "localhost");
        Self { running, origin }
    }

    async fn ask(
        &self,
        method: Method,
        path: &str,
        body: Value,
        signature: Option<&str>,
    ) -> (u16, Value) {
        let mut headers = vec![
            ("origin", self.origin.as_str()),
            ("host", self.origin.trim_start_matches("http://")),
        ];
        headers.extend(signature.map(|signature| ("x-lattice-signature", signature)));
        self.running.ask_with(method, path, body, &headers).await
    }

    async fn add(&self, key: &SecurityKey, label: &str, signature: Option<&str>) -> (u16, Value) {
        let body = self.made(key, label).await;
        self.ask(Method::POST, "/api/vault/passkeys", body, signature)
            .await
    }

    async fn made(&self, key: &SecurityKey, label: &str) -> Value {
        let options = "/api/vault/passkeys/options";
        let (status, asked) = self.ask(Method::POST, options, json!({}), None).await;
        assert_eq!(status, 200, "{asked}");
        assert_eq!(asked["rp_id"], "localhost");
        let (client_data, attestation) = key.make(asked["challenge"].as_str().unwrap());
        json!({"label": label, "client_data": client_data, "attestation": attestation,
               "secret": encoded(SECRET)})
    }

    /// The header that signs one request.
    async fn sign(
        &self,
        key: &mut SecurityKey,
        method: &Method,
        path: &str,
        body: &Value,
    ) -> String {
        let digest = encoded(Sha256::digest(body.to_string()));
        let wanted = json!({"method": method.as_str(), "path": path, "body_sha256": digest});
        let options = "/api/vault/signing/options";
        let (status, asked) = self.ask(Method::POST, options, wanted, None).await;
        assert_eq!(status, 200, "{asked}");
        assert!(asked["keys"]
            .as_array()
            .unwrap()
            .contains(&json!(key.name())));
        let answer = key.approve(asked["challenge"].as_str().unwrap());
        encoded(serde_json::to_vec(&answer).unwrap())
    }
}

#[tokio::test]
async fn risky_requests_wait_for_the_security_key() {
    let home = Home::new().await;
    let running = home.start().await;
    let browser = Browser::new(&running);
    let mut key = SecurityKey::new(&browser.origin, "localhost");
    let options = "/api/vault/passkeys/options";
    let (status, _) = browser.ask(Method::POST, options, json!({}), None).await;
    assert_eq!(status, 409, "keys live in the encrypted key file");
    let made = running
        .ok(Method::POST, "/api/vault/protect", json!({}))
        .await;
    let code = made["recovery_code"].as_str().unwrap().to_owned();
    assert_eq!(running.vault().await["recovery"], true);
    let (status, _) = running.ask(Method::POST, options, json!({})).await;
    assert_eq!(status, 409, "a page without a name cannot use keys");

    let on = json!({"signs_risky": true});
    let (status, _) = browser
        .ask(Method::PUT, "/api/vault/signing", on.clone(), None)
        .await;
    assert_eq!(status, 409, "nobody could sign yet");
    let body = browser.made(&key, " Desk key ").await;
    let path = "/api/vault/passkeys";
    let (status, listed) = browser.ask(Method::POST, path, body.clone(), None).await;
    assert_eq!(status, 200, "{listed}");
    let (status, _) = browser.ask(Method::POST, path, body, None).await;
    assert_eq!(status, 410, "a registration that is over says so");
    assert_eq!(listed["passkeys"][0]["label"], "Desk key");
    assert_eq!(listed["passkeys"][0]["opens_folder"], true);
    assert_eq!(listed["signs_risky"], false);

    let approve = "/permissions/approve/unknown";
    let (unsigned, _) = browser.ask(Method::POST, approve, json!({}), None).await;
    assert_ne!(unsigned, 428);
    let (status, rule) = browser
        .ask(Method::PUT, "/api/vault/signing", on, None)
        .await;
    assert_eq!(
        (status, &rule["signs_risky"]),
        (200, &json!(true)),
        "{rule}"
    );

    for path in [approve, "/agent/resume", "/rust/agent/resume"] {
        let (status, refusal) = browser
            .ask(Method::POST, path, json!({"approved": true}), None)
            .await;
        assert_eq!(status, 428, "{path}");
        assert_eq!(refusal["error"], "signature_required");
    }
    let step = "/workflows/api/runs/none/steps/none/approve";
    let archive = "/workspace/orgs/none/archive";
    for (path, body, asks) in [
        ("/agent/resume", json!({"approved": false}), false),
        ("/agent/resume", json!({"approve": false}), false),
        (
            "/agent/resume",
            json!({"approved": false, "approve": true}),
            true,
        ),
        ("/agent/resume", json!({}), true),
        (step, json!({}), false),
        (step, json!({"approval_token": "one"}), true),
        (archive, json!({"approved": false}), true),
    ] {
        let told = format!("{path} {body}");
        let (status, _) = browser.ask(Method::POST, path, body, None).await;
        assert_eq!(status == 428, asks, "{told}");
    }

    let body = json!({"note": 1});
    let signed = browser.sign(&mut key, &Method::POST, approve, &body).await;
    let other = json!({"note": 2});
    let (status, _) = browser
        .ask(Method::POST, approve, other, Some(&signed))
        .await;
    assert_eq!(status, 403, "a signature is for one body");
    let signed = browser.sign(&mut key, &Method::POST, approve, &body).await;
    let (status, _) = browser
        .ask(Method::POST, approve, body.clone(), Some(&signed))
        .await;
    assert_eq!(status, unsigned, "the route itself answers");
    let (status, _) = browser
        .ask(Method::POST, approve, body.clone(), Some(&signed))
        .await;
    assert_eq!(status, 403, "a signature counts once");
    let mut stranger = SecurityKey::new(&browser.origin, "localhost");
    stranger.id.clone_from(&key.id);
    let forged = browser
        .sign(&mut stranger, &Method::POST, approve, &body)
        .await;
    let (status, _) = browser
        .ask(Method::POST, approve, body, Some(&forged))
        .await;
    assert_eq!(status, 403);

    let second = SecurityKey::ed25519(&browser.origin, "localhost");
    assert_eq!(browser.add(&second, "Spare", None).await.0, 428);
    let body = browser.made(&second, "Spare").await;
    let path = "/api/vault/passkeys";
    let signed = browser.sign(&mut key, &Method::POST, path, &body).await;
    let (status, listed) = browser.ask(Method::POST, path, body, Some(&signed)).await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["passkeys"].as_array().unwrap().len(), 2);

    let off = |code: Option<&str>| json!({"signs_risky": false, "recovery_code": code});
    let rule = "/api/vault/signing";
    let (status, _) = browser.ask(Method::PUT, rule, off(None), None).await;
    assert_eq!(status, 428);
    let wrong = off(Some("2222-2222"));
    assert_ne!(browser.ask(Method::PUT, rule, wrong, None).await.0, 200);
    let signed = browser.sign(&mut key, &Method::PUT, rule, &off(None)).await;
    let (status, _) = browser
        .ask(Method::PUT, rule, off(None), Some(&signed))
        .await;
    assert_eq!(status, 200);
    let on = json!({"signs_risky": true});
    assert_eq!(browser.ask(Method::PUT, rule, on, None).await.0, 200);
    let (status, _) = browser.ask(Method::PUT, rule, off(Some(&code)), None).await;
    assert_eq!(status, 200, "a lost key does not lock anybody out");

    running.stop().await;
    home.forget_this_device();
    let mut locked = home.launch();
    let door = locked.door("locked").await;
    assert_eq!(door["passkeys"][0]["id"], json!(key.name()));
    let open = |secret: [u8; 32]| {
        let given = json!({"with": "passkey", "id": key.name(), "secret": encoded(secret)});
        locked
            .http
            .post(format!("{}/vault/door/open", locked.base))
            .json(&given)
    };
    assert_eq!(open([8; 32]).send().await.unwrap().status(), 422);
    assert_eq!(open(SECRET).send().await.unwrap().status(), 200);
    locked.product().await;
    let listed = locked
        .ok(Method::GET, "/api/vault/passkeys", Value::Null)
        .await;
    assert_eq!(listed["passkeys"].as_array().unwrap().len(), 2);
    let removed = format!("/api/vault/passkeys/{}", key.name());
    let left = locked.ok(Method::DELETE, &removed, json!({})).await;
    assert_eq!(left["passkeys"].as_array().unwrap().len(), 1);
    locked.stop().await;
    assert_eq!(home.files_with("Spare"), Vec::<String>::new());
}
