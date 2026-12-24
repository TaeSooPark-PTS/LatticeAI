#[path = "common/product_controls.rs"]
mod product_controls;

use std::collections::BTreeSet;
use std::path::Path;

use axum::body::{to_bytes, Body};
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use lattice_host::gateway::packs::MOUNTED;
use lattice_host::gateway::product::product_router;
use lattice_plugin_api::bundle::Draft;
use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::signature::{Ed25519Signer, Signer};
use serde_json::{json, Value};
use tower::ServiceExt;

use product_controls::{product, request};

const ADMIN: &str = "admin@lattice.test";
const MEMBER: &str = "member@lattice.test";
const CONTRACT: &str = include_str!("../../fixtures/openapi/packs.json");

struct Desk {
    router: Router,
    tokens: Vec<String>,
    _folder: tempfile::TempDir,
}

impl Desk {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (state, tokens) = product(folder.path(), &[ADMIN, MEMBER]);
        let mut users = state.auth.users().load();
        let mut admin = users.get(ADMIN).unwrap().clone();
        admin.insert("role".into(), json!("admin"));
        users.insert(ADMIN, admin);
        state.auth.users().save(&users);
        Self {
            router: product_router(&state),
            tokens,
            _folder: folder,
        }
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

    async fn send(&self, who: usize, path: &str, content: Vec<u8>) -> (StatusCode, Value) {
        let request = Request::post(path)
            .header("authorization", format!("Bearer {}", self.tokens[who]))
            .body(Body::from(content))
            .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }
}

fn bundle(folder: &Path, signer: &Ed25519Signer) -> Vec<u8> {
    let target = lattice_packs::packs::own_target();
    let programs = folder.join("bin").join(&target);
    std::fs::create_dir_all(&programs).unwrap();
    std::fs::write(programs.join("quiet"), b"#!/bin/sh\n").unwrap();
    let text = |en: &str| json!({"en": en, "ko": en});
    let manifest = json!({
        "schema": "lattice.pack.v1", "id": "quiet", "version": "1.0.0", "kind": "native",
        "pool": "data", "protocol": {"major": 3, "minor": 0}, "name": text("Quiet"),
        "description": text("Says nothing."), "license": "MIT",
        "limits": {"memory_mib": 64, "timeout_ms": 1000, "output_mib": 1},
        "capabilities": {"graph": true},
        "actions": [{
            "name": "wait", "title": text("Wait"), "description": text("Waits."),
            "input": {"type": "object", "additionalProperties": false, "properties": {}},
            "output": {"type": "object", "additionalProperties": false, "properties": {}}
        }]
    });
    std::fs::write(folder.join("pack.json"), manifest.to_string()).unwrap();
    let mut file = std::io::Cursor::new(Vec::new());
    let draft = Draft::pack(folder).unwrap();
    draft.write(&[signer], None, &mut file).unwrap();
    file.into_inner()
}

#[test]
fn the_contract_names_every_route() {
    let contract: Value = serde_json::from_str(CONTRACT).unwrap();
    let written: BTreeSet<(String, String)> = contract["paths"]
        .as_object()
        .unwrap()
        .iter()
        .flat_map(|(path, methods)| {
            let path = path.replace('{', ":").replace('}', "");
            let methods = methods.as_object().unwrap().keys();
            methods.map(move |method| (method.to_uppercase(), path.clone()))
        })
        .collect();
    let mounted: BTreeSet<_> = MOUNTED
        .iter()
        .map(|(method, path)| ((*method).to_owned(), (*path).to_owned()))
        .collect();
    assert_eq!(written, mounted);
}

#[tokio::test]
async fn only_an_admin_changes_what_is_installed() {
    let desk = Desk::new();
    let changes = [
        (Method::POST, "/api/packs/install", json!({"pack": "x"})),
        (Method::DELETE, "/api/packs/installed/x", json!({})),
        (
            Method::POST,
            "/api/packs/installed/x/enable",
            json!({"rights": ""}),
        ),
        (Method::POST, "/api/packs/installed/x/disable", json!({})),
        (Method::POST, "/api/packs/installed/x/rollback", json!({})),
        (
            Method::POST,
            "/api/packs/installed/x/hosts",
            json!({"hosts": []}),
        ),
        (Method::GET, "/api/packs/keys", json!({})),
        (
            Method::POST,
            "/api/packs/keys",
            json!({"public_key": "", "publisher": ""}),
        ),
        (Method::DELETE, "/api/packs/keys/x", json!({})),
    ];
    for (method, path, body) in changes {
        let (status, _) = desk.call(1, method, path, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    let (status, _) = desk.send(1, "/api/packs/bundles", vec![1]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = desk.call(1, Method::GET, "/api/packs", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_bundle_needs_a_trusted_key_and_consent_to_its_rights() {
    let desk = Desk::new();
    let signer = Ed25519Signer::from_seed(&[5; 32]);
    let folder = tempfile::tempdir().unwrap();
    let content = bundle(folder.path(), &signer);
    let path = "/api/packs/bundles?name=quiet.latticepack";
    let (status, _) = desk.send(0, path, content.clone()).await;
    assert_ne!(status, StatusCode::OK, "nobody trusts the key yet");

    let public_key = Checksum(signer.public_key()).to_string();
    let key = json!({"public_key": public_key, "publisher": "Friend"});
    let (status, _) = desk.call(0, Method::POST, "/api/packs/keys", key).await;
    assert_eq!(status, StatusCode::OK);
    let mut changed = content.clone();
    let middle = changed.len() / 2;
    changed[middle] ^= 1;
    let (status, _) = desk.send(0, path, changed).await;
    assert_ne!(status, StatusCode::OK, "a changed bundle is refused");

    let (status, offer) = desk.send(0, path, content).await;
    assert_eq!(status, StatusCode::OK, "{offer}");
    assert_eq!(offer["pack"]["publisher"], "Friend");
    let wanted = json!({"bundle": offer["bundle"]});
    let (status, answer) = desk
        .call(0, Method::POST, "/api/packs/install", wanted)
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    let run = json!({"action": "wait"});
    let runs = "/api/packs/installed/quiet/runs";
    let (status, _) = desk.call(1, Method::POST, runs, run.clone()).await;
    assert!(status.is_client_error(), "a pack that is off does not run");
    let enable = "/api/packs/installed/quiet/enable";
    let (status, _) = desk
        .call(0, Method::POST, enable, json!({"rights": "others"}))
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let agreed = json!({"rights": offer["pack"]["rights"]});
    let (status, _) = desk.call(0, Method::POST, enable, agreed).await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = desk.call(1, Method::GET, "/api/packs", Value::Null).await;
    assert_eq!(list["packs"][0]["agreed"], true);

    let revoke = format!("/api/packs/keys/{public_key}");
    let (status, answer) = desk.call(0, Method::DELETE, &revoke, json!({})).await;
    assert_eq!(
        (status, &answer["stopped"]),
        (StatusCode::OK, &json!(["quiet"]))
    );
    let (status, _) = desk.call(1, Method::POST, runs, run).await;
    assert!(!status.is_success(), "its key is not trusted any more");
}

#[tokio::test]
async fn files_and_runs_belong_to_one_person() {
    let desk = Desk::new();
    let (status, sent) = desk
        .send(0, "/api/packs/files?name=../a.txt", b"mine".to_vec())
        .await;
    assert_eq!((status, &sent["size"]), (StatusCode::OK, &json!(4)));
    let bundle = json!({"bundle": sent["file"]});
    let (status, answer) = desk
        .call(0, Method::POST, "/api/packs/install", bundle)
        .await;
    assert!(!status.is_success(), "a text is not a bundle: {answer}");

    let order = json!({"action": "wait", "files": [{"slot": "file", "file": sent["file"]}]});
    let (status, answer) = desk
        .call(1, Method::POST, "/api/packs/installed/quiet/runs", order)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(answer["detail"], "no such file");
    for path in ["/api/packs/runs/other", "/api/packs/runs/other/files/0"] {
        let (status, _) = desk.call(1, Method::GET, path, Value::Null).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let (_, runs) = desk
        .call(1, Method::GET, "/api/packs/runs", Value::Null)
        .await;
    assert_eq!(runs, json!({"runs": []}));
    let (status, _) = desk
        .call(
            1,
            Method::POST,
            "/api/packs/questions/x",
            json!({"approve": true}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
