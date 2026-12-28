//! The page of a pack on the owner's other devices, through a real TLS connection.

#[path = "common/product_controls.rs"]
mod product_controls;

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use lattice_host::gateway::packs::nearby::Own;
use lattice_host::gateway::packs::{router, PacksState};
use lattice_packs::packs::{own_target, Setup};
use lattice_packs::services::Services;
use lattice_plugin_api::bundle::Draft;
use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::signature::{Ed25519Signer, Signer};
use lattice_plugin_api::types::PackResult;
use lattice_retrieval::search_api::RetrievalApiState;
use reqwest::Certificate;
use serde_json::{json, Value};
use tower::ServiceExt;

use product_controls::{product, request};

const ADMIN: &str = "admin@lattice.test";
const MEMBER: &str = "member@lattice.test";

struct Nothing;
impl Services for Nothing {}

#[expect(
    clippy::unnecessary_wraps,
    reason = "the place of a real computer can be missing"
)]
fn here() -> PackResult<Own> {
    Ok(Own {
        name: "desk.local".into(),
        address: std::net::Ipv4Addr::LOCALHOST,
    })
}

struct Desk {
    router: Router,
    tokens: Vec<String>,
    folder: tempfile::TempDir,
}

fn bundle(folder: &Path, signer: &Ed25519Signer) -> std::path::PathBuf {
    let programs = folder.join("bin").join(own_target());
    std::fs::create_dir_all(&programs).unwrap();
    let program = format!("memo{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(programs.join(program), b"#!/bin/sh\n").unwrap();
    std::fs::create_dir_all(folder.join("ui/phone")).unwrap();
    std::fs::write(folder.join("ui/phone/index.html"), "<p>phone</p>").unwrap();
    std::fs::write(folder.join("ui/secret.html"), "for the computer").unwrap();
    let text = |en: &str| json!({"en": en, "ko": en});
    let manifest = json!({
        "schema": "lattice.pack.v1", "id": "memo", "version": "1.0.0", "kind": "native",
        "pool": "data", "protocol": {"major": 3, "minor": 0}, "name": text("Memo"),
        "description": text("Memos."), "license": "MIT",
        "limits": {"memory_mib": 64, "timeout_ms": 1000, "output_mib": 1},
        "capabilities": {"nearby": {"page": "phone"}},
        "actions": [{
            "name": "wait", "title": text("Wait"), "description": text("Waits."),
            "input": {"type": "object", "additionalProperties": false, "properties": {}},
            "output": {"type": "object", "additionalProperties": false, "properties": {}}
        }]
    });
    std::fs::write(folder.join("pack.json"), manifest.to_string()).unwrap();
    let path = folder.with_extension("latticepack");
    let mut file = std::fs::File::create(&path).unwrap();
    Draft::pack(folder)
        .unwrap()
        .write(&[signer], None, &mut file)
        .unwrap();
    path
}

impl Desk {
    /// A computer with one pack that is on.
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (state, tokens) = product(folder.path(), &[ADMIN, MEMBER]);
        let mut users = state.auth.users().load();
        let mut admin = users.get(ADMIN).unwrap().clone();
        admin.insert("role".into(), json!("admin"));
        users.insert(ADMIN, admin);
        state.auth.users().save(&users).unwrap();
        let signer = Ed25519Signer::from_seed(&[5; 32]);
        let shipped = folder.path().join("shipped");
        std::fs::create_dir_all(shipped.join("memo")).unwrap();
        bundle(&shipped.join("memo"), &signer);
        let setup = Setup {
            root: folder.path().join("own-packs"),
            shipped: Some(shipped),
            plugin_host: None,
            memory: 8 << 30,
            target: own_target(),
        };
        let retrieval = Arc::new(RetrievalApiState::new(
            Arc::clone(&state.auth),
            Some(Arc::clone(&state.store)),
            state.config.clone(),
        ));
        let packs =
            PacksState::with_setup(Arc::clone(&state.auth), retrieval, setup, Arc::new(Nothing));
        let desk = Self {
            router: router(packs.with_own(here)),
            tokens,
            folder,
        };
        let public_key = Checksum(signer.public_key()).to_string();
        let key = json!({"public_key": public_key, "publisher": "Friend"});
        assert_eq!(desk.post("/api/packs/keys", key).await.0, StatusCode::OK);
        let (status, answer) = desk
            .post("/api/packs/install", json!({"pack": "memo"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let list = desk.call(0, Method::GET, "/api/packs", Value::Null).await.1;
        let rights = json!({"rights": list["packs"][0]["rights"]});
        let (status, answer) = desk.post("/api/packs/installed/memo/enable", rights).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        desk
    }

    async fn call(
        &self,
        who: usize,
        method: Method,
        path: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        let token = &self.tokens[who];
        let (status, _, answer) = request(&self.router, method, path, token, None, body).await;
        (status, answer)
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.call(0, Method::POST, path, body).await
    }

    /// Deletes something, which has no answer to read.
    async fn delete(&self, path: &str) -> StatusCode {
        let asked = Request::delete(path)
            .header("authorization", format!("Bearer {}", self.tokens[0]))
            .body(Body::empty())
            .unwrap();
        self.router.clone().oneshot(asked).await.unwrap().status()
    }

    async fn on(&self) -> String {
        let wanted = json!({"pack": "memo", "minutes": 5});
        let (status, answer) = self.post("/api/packs/nearby/on", wanted).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["on"]["origin"].as_str().unwrap().to_owned()
    }

    /// Another device that trusts the authority of this computer.
    fn phone(&self) -> reqwest::Client {
        let authority = self.folder.path().join("own-packs/nearby/authority.crt");
        let authority = Certificate::from_der(&std::fs::read(authority).unwrap()).unwrap();
        reqwest::Client::builder()
            .no_proxy()
            .tls_certs_only([authority])
            .resolve("desk.local", "127.0.0.1:0".parse().unwrap())
            .build()
            .unwrap()
    }
}

fn a_box(letter: char) -> String {
    letter.to_string().repeat(64)
}

#[tokio::test]
async fn a_phone_reaches_one_page_and_its_box_and_nothing_else() {
    let desk = Desk::new().await;
    let shown = desk
        .call(0, Method::GET, "/api/packs/nearby", Value::Null)
        .await
        .1;
    assert_eq!(shown, json!({"on": null, "boxes": []}));
    let link = json!({"box": a_box('a'), "fragment": "key=abc", "label": "Phone"});
    let (status, _) = desk.post("/api/packs/nearby/links", link.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "the page is off");

    let origin = desk.on().await;
    let phone = desk.phone();
    let (status, made) = desk.post("/api/packs/nearby/links", link).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let url = made["url"].as_str().unwrap();
    assert_eq!(
        url,
        format!("{origin}/page/memo/index.html#box={}&key=abc", a_box('a'))
    );
    assert!(made["qr"]["size"].as_u64().unwrap() > 20);

    let page = phone.get(format!("{origin}/")).send().await.unwrap();
    let policy = page.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(policy.contains("default-src 'none'") && policy.contains("wss://desk.local:"));
    assert_eq!(page.text().await.unwrap(), "<p>phone</p>");
    for hidden in [
        "/page/memo/../secret.html",
        "/page/memo/%2e%2e/secret.html",
        "/page/other/index.html",
        "/api/packs",
        "/plugins/memo/index.html",
    ] {
        let answer = phone.get(format!("{origin}{hidden}")).send().await.unwrap();
        assert_eq!(answer.status(), 404, "{hidden}");
    }

    let place = format!("{origin}/box/{}", a_box('a'));
    let sent = phone.post(&place).body("sealed").send().await.unwrap();
    assert_eq!(sent.status(), 201);
    let elsewhere = phone.post(format!("{origin}/box/{}", a_box('b')));
    assert_eq!(elsewhere.body("x").send().await.unwrap().status(), 404);
    let foreign = phone.post(&place).header("origin", "https://evil.example");
    assert_eq!(foreign.body("x").send().await.unwrap().status(), 421);

    let boxes = desk
        .call(0, Method::GET, "/api/packs/nearby", Value::Null)
        .await
        .1;
    let item = boxes["boxes"][0]["items"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let path = format!("/api/packs/nearby/boxes/{}/items/{item}", a_box('a'));
    let (status, taken) = desk.post(&path, Value::Null).await;
    assert_eq!((status, &taken["size"]), (StatusCode::OK, &json!(6)));
    assert_eq!(desk.delete(&path).await, StatusCode::NO_CONTENT);
    assert_eq!(desk.post(&path, Value::Null).await.0, StatusCode::NOT_FOUND);

    let (status, _) = desk
        .post("/api/packs/installed/memo/disable", Value::Null)
        .await;
    assert_eq!(status, StatusCode::OK);
    let after = phone.get(format!("{origin}/")).send().await;
    assert!(
        after.is_err() || after.unwrap().status() == 410,
        "the page went off"
    );
}

#[tokio::test]
async fn only_an_admin_switches_a_page_on() {
    let desk = Desk::new().await;
    let one = format!("/api/packs/nearby/boxes/{}", a_box('a'));
    let item = format!("{one}/items/000000000001");
    for (method, path) in [
        (Method::GET, "/api/packs/nearby"),
        (Method::GET, "/api/packs/nearby/authority"),
        (Method::POST, "/api/packs/nearby/on"),
        (Method::POST, "/api/packs/nearby/off"),
        (Method::POST, "/api/packs/nearby/links"),
        (Method::DELETE, one.as_str()),
        (Method::POST, item.as_str()),
        (Method::DELETE, item.as_str()),
    ] {
        let (status, _) = desk.call(1, method, path, json!({})).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    for minutes in [0, 121] {
        let wanted = json!({"pack": "memo", "minutes": minutes});
        let (status, _) = desk.post("/api/packs/nearby/on", wanted).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}

#[tokio::test]
async fn the_authority_stays_and_vouches_for_nobody_else() {
    let desk = Desk::new().await;
    let origin = desk.on().await;
    let seen = desk
        .call(0, Method::GET, "/api/packs/nearby/authority", Value::Null)
        .await
        .1;
    assert_eq!(seen["fingerprint"].as_str().unwrap().len(), 95);
    assert!(seen["page"]["url"]
        .as_str()
        .unwrap()
        .starts_with("https://127.0.0.1:"));
    let again = desk.on().await;
    assert_eq!(
        origin.rsplit_once(':').unwrap().0,
        again.rsplit_once(':').unwrap().0
    );
    let after = desk
        .call(0, Method::GET, "/api/packs/nearby/authority", Value::Null)
        .await
        .1;
    assert_eq!(after["fingerprint"], seen["fingerprint"]);
    assert!(desk
        .phone()
        .get(&again)
        .send()
        .await
        .unwrap()
        .status()
        .is_success());
    let stranger = reqwest::Client::builder().no_proxy().build().unwrap();
    let asked = stranger.get(again.replace("desk.local", "127.0.0.1"));
    assert!(asked.send().await.is_err(), "nobody trusts it unasked");
    let numeric = desk.phone().get(again.replace("desk.local", "127.0.0.1"));
    assert!(
        numeric.send().await.is_err(),
        "loopback is no private network"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let key = desk.folder.path().join("own-packs/nearby/authority.key");
        assert_eq!(key.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

#[tokio::test]
async fn a_room_passes_sealed_frames_to_the_others() {
    let desk = Desk::new().await;
    let origin = desk.on().await;
    let link = json!({"box": a_box('c')});
    assert_eq!(
        desk.post("/api/packs/nearby/links", link).await.0,
        StatusCode::OK
    );
    let address = origin.replace("https://desk.local", "127.0.0.1");
    let authority = desk.folder.path().join("own-packs/nearby/authority.crt");
    let mut roots = tokio_rustls::rustls::RootCertStore::empty();
    roots.add(std::fs::read(authority).unwrap().into()).unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let config = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let config = tokio_rustls::TlsConnector::from(Arc::new(config));
    let join = |room: String| {
        let (config, address, origin) = (config.clone(), address.clone(), origin.clone());
        async move {
            let stream = tokio::net::TcpStream::connect(address).await.unwrap();
            let name = "desk.local".try_into().unwrap();
            let stream = config.connect(name, stream).await.unwrap();
            let url = format!("{}/room/{room}", origin.replace("https", "wss"));
            tokio_tungstenite::client_async(url, stream).await
        }
    };
    assert!(join(a_box('d')).await.is_err(), "no such room");
    let (mut one, _) = join(a_box('c')).await.unwrap();
    let (mut two, _) = join(a_box('c')).await.unwrap();
    let frame = tokio_tungstenite::tungstenite::Message::binary(vec![1, 2, 3]);
    one.send(frame.clone()).await.unwrap();
    let got = loop {
        let message = two.next().await.unwrap().unwrap();
        if message.is_binary() {
            break message;
        }
    };
    assert_eq!(got, frame);
    desk.post("/api/packs/nearby/off", Value::Null).await;
    let ended = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(Ok(message)) = two.next().await {
            if message.is_close() {
                break;
            }
        }
    });
    assert!(ended.await.is_ok(), "a room ends with its page");
}
