#![allow(dead_code)]
//! The product with packs that `cargo pack build` made in `plugins/dist`.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::body::{to_bytes, Body};
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::gateway::product::product_router;
use lattice_plugin_api::bundle::Draft;
use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::signature::{Ed25519Signer, Signer};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::product_controls::{product, request};

pub const ADMIN: &str = "admin@lattice.test";
pub const MEMBER: &str = "member@lattice.test";

pub struct Desk {
    pub state: OneDoorState,
    pub router: Router,
    pub tokens: Vec<String>,
    folder: tempfile::TempDir,
}

fn built(id: &str) -> PathBuf {
    let dist = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins/dist");
    let start = format!("{id}-");
    let found = std::fs::read_dir(dist)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .find(|entry| entry.file_name().to_string_lossy().starts_with(&start));
    found
        .unwrap_or_else(|| panic!("run `cargo pack build {id}` in plugins/ first"))
        .path()
}

/// Puts a program of this workspace beside the test, where the product looks for it.
pub fn install_helper(name: &str) {
    let own = std::env::current_exe().unwrap();
    let beside = own.parent().unwrap();
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let made = beside
        .ancestors()
        .skip(1)
        .map(|folder| folder.join(&file))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("build the program {name} first"));
    let part = tempfile::NamedTempFile::new_in(beside).unwrap();
    std::fs::copy(&made, part.path()).unwrap();
    part.into_temp_path().persist(beside.join(file)).unwrap();
}

impl Desk {
    pub fn new() -> Self {
        Self::with(|_| {})
    }

    /// [`Desk::with`], able to run WebAssembly packs.
    pub fn with_plugin_host(change: impl FnOnce(&mut OneDoorState)) -> Self {
        static INSTALLED: std::sync::Once = std::sync::Once::new();
        INSTALLED.call_once(|| install_helper("lattice-pluginhostd"));
        Self::with(change)
    }

    /// The product after a change to its state.
    pub fn with(change: impl FnOnce(&mut OneDoorState)) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (mut state, tokens) = product(folder.path(), &[ADMIN, MEMBER]);
        let mut users = state.auth.users().load();
        let mut admin = users.get(ADMIN).unwrap().clone();
        admin.insert("role".into(), json!("admin"));
        users.insert(ADMIN, admin);
        state.auth.users().save(&users).unwrap();
        change(&mut state);
        Self {
            router: product_router(&state),
            state,
            tokens,
            folder,
        }
    }

    pub async fn call(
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

    /// What the product says to a request whose answer may be empty.
    pub async fn status(&self, who: usize, method: Method, path: &str, body: Value) -> StatusCode {
        let sent = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {}", self.tokens[who]))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        self.router.clone().oneshot(sent).await.unwrap().status()
    }

    pub async fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.call(0, Method::POST, path, body).await;
        assert!(status.is_success(), "{path}: {status} {answer}");
        answer
    }

    /// Installs a built pack the way an administrator does, and switches it on.
    ///
    /// The product has to be opened by [`Desk::with_plugin_host`] for a WebAssembly pack.
    pub async fn install(&self, id: &str) {
        let signer = Ed25519Signer::from_seed(&[5; 32]);
        let mut file = std::io::Cursor::new(Vec::new());
        let draft = Draft::pack(&built(id)).unwrap();
        draft.write(&[&signer], None, &mut file).unwrap();
        self.post(
            "/api/packs/keys",
            json!({"public_key": Checksum(signer.public_key()).to_string(), "publisher": "Tests"}),
        )
        .await;
        let sent = Request::post(format!("/api/packs/bundles?name={id}.latticepack"))
            .header("authorization", format!("Bearer {}", self.tokens[0]))
            .body(Body::from(file.into_inner()))
            .unwrap();
        let response = self.router.clone().oneshot(sent).await.unwrap();
        let body = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let seen: Value = serde_json::from_slice(&body).unwrap();
        self.post("/api/packs/install", json!({"bundle": seen["bundle"]}))
            .await;
        self.post(
            &format!("/api/packs/installed/{id}/enable"),
            json!({"rights": seen["pack"]["rights"]}),
        )
        .await;
    }

    pub async fn start(&self, pack: &str, action: &str, input: Value) -> String {
        let order = json!({"action": action, "input": input, "locale": "en"});
        let path = format!("/api/packs/installed/{pack}/runs");
        let run = self.post(&path, order).await;
        run["run"]
            .as_str()
            .or(run["id"].as_str())
            .unwrap()
            .to_owned()
    }

    pub async fn view(&self, run: &str) -> Value {
        let path = format!("/api/packs/runs/{run}");
        self.call(0, Method::GET, &path, Value::Null).await.1["run"].clone()
    }

    /// Waits for the end of a run.
    pub async fn end(&self, run: &str) -> Value {
        let since = Instant::now();
        loop {
            let seen = self.view(run).await;
            if seen["status"] != "running" {
                return seen;
            }
            assert!(
                since.elapsed() < Duration::from_secs(60),
                "no end: {seen} {:?}",
                self.questions().await
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    pub async fn run(&self, pack: &str, action: &str, input: Value) -> Value {
        let run = self.start(pack, action, input).await;
        self.end(&run).await
    }

    pub async fn questions(&self) -> Vec<Value> {
        let path = "/api/packs/questions";
        let answer = self.call(0, Method::GET, path, Value::Null).await.1;
        answer["questions"].as_array().cloned().unwrap_or_default()
    }

    /// Waits for the question of a run.
    pub async fn question(&self) -> Value {
        for _ in 0..500 {
            if let Some(question) = self.questions().await.pop() {
                return question;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("nobody was asked");
    }

    pub async fn answer(&self, question: &Value, approve: bool) {
        let id = question["id"].as_str().unwrap();
        let path = format!("/api/packs/questions/{id}");
        self.post(&path, json!({"approve": approve})).await;
    }

    /// Runs an action that asks, with this answer.
    pub async fn run_asked(&self, pack: &str, action: &str, input: Value, approve: bool) -> Value {
        let run = self.start(pack, action, input).await;
        let question = self.question().await;
        self.answer(&question, approve).await;
        self.end(&run).await
    }
}
