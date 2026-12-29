mod common;
#[path = "common/product_controls.rs"]
mod product_controls;

use std::sync::Arc;
use std::time::Duration;

use common::{client, FixedProvider, TestGateway};
use lattice_auth::governance::policy::DefaultPolicyEngine;
use lattice_auth::{stable_user_id, ExecutionLocation, Users};
use lattice_harness_api::computer::KillSwitch;
use lattice_harness_api::modality::{ImageCaptioner, ImageGenerator};
use lattice_harness_api::security::{
    ActionKind, ActionRequest, AutonomyMode, PolicyEngine, ProcessRole, SecretStore,
};
use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_host::gateway::harness::media_runtime::{MediaLoader, MediaRuntime, OnnxMediaLoader};
use lattice_host::gateway::harness::setup_jobs::SetupJobs;
use lattice_host::gateway::harness::HarnessRuntime;
use lattice_host::gateway::onedoor::OneDoorState;
use lattice_host::worker_gateway::settings::HarnessSettings;
use lattice_host::GatewayState;
use lattice_ipc::MemorySecretStore;
use lattice_rag::onnx::fixture_media::MediaFixture;
use lattice_rag::onnx::{models_root, sha256_hex, ModelKind};
use product_controls::{product, request};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const ORIGIN: &str = "http://127.0.0.1:1";
const ADMIN: &str = "media-admin@lattice.test";
const MEMBER: &str = "media-member@lattice.test";

struct Media {
    gateway: TestGateway,
    product: Arc<OneDoorState>,
    runtime: Arc<HarnessRuntime>,
    admin: String,
    member: String,
    _dir: tempfile::TempDir,
}

fn short_dir() -> tempfile::TempDir {
    let mut builder = tempfile::Builder::new();
    builder.prefix("lm");
    #[cfg(unix)]
    let fixture = builder.tempdir_in("/tmp");
    #[cfg(windows)]
    let fixture = builder.tempdir();
    fixture.expect("tempdir")
}

async fn start(jobs: Option<SetupJobs>) -> Media {
    let dir = short_dir();
    let (state, tokens) = product(dir.path(), &[ADMIN, MEMBER]);
    let mut users = Users::new();
    for (email, role) in [(ADMIN, "admin"), (MEMBER, "user")] {
        let user =
            json!({"email": email, "id": stable_user_id(email), "role": role, "disabled": false});
        users.insert(email, user.as_object().expect("user").clone());
    }
    state.auth.users().save(&users).unwrap();
    let product = Arc::new(state);
    let policy: Arc<dyn PolicyEngine> = Arc::new(DefaultPolicyEngine::new(
        HarnessSettings::new(&product.data_dir, &product.agent_root).policy_config(),
    ));
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new(policy));
    let mut runtime = HarnessRuntime::from_product(
        &product,
        ORIGIN,
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_secret_store(secrets);
    if let Some(jobs) = jobs {
        runtime = runtime.with_setup_jobs(jobs);
    }
    let runtime = Arc::new(runtime);
    let state = GatewayState::with_client(
        Arc::new(FixedProvider::new(ORIGIN.to_string(), 1)),
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .expect("state")
    .with_agent_root(&product.agent_root)
    .with_product(Arc::clone(&product))
    .with_harness(Some(Arc::clone(&runtime)));
    let gateway = TestGateway::start_with_state(state).await;
    Media {
        gateway,
        product,
        runtime,
        admin: tokens[0].clone(),
        member: tokens[1].clone(),
        _dir: dir,
    }
}

impl Media {
    async fn send(
        &self,
        token: &str,
        method: lattice_egress::Method,
        path: &str,
        body: Option<Value>,
    ) -> (lattice_egress::StatusCode, Value) {
        let mut request = client()
            .request(method, self.gateway.url(path))
            .header("authorization", format!("Bearer {token}"));
        if let Some(body) = body {
            request = request
                .header("content-type", "application/json")
                .body(body.to_string());
        }
        let response = request.send().await.expect("send");
        let status = response.status();
        (status, response.json().await.expect("json"))
    }

    async fn post(&self, path: &str, body: Value) -> (lattice_egress::StatusCode, Value) {
        self.send(&self.admin, lattice_egress::Method::POST, path, Some(body))
            .await
    }

    async fn get(&self, path: &str) -> (lattice_egress::StatusCode, Value) {
        self.send(&self.admin, lattice_egress::Method::GET, path, None)
            .await
    }

    async fn wait_for(&self, name: &str) -> Value {
        for _ in 0..500 {
            let (_, body) = self
                .get(&format!("/harness/models/setup/progress?name={name}"))
                .await;
            if body["job"]["finished"] == true {
                return body["job"].clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("setup job {name} never finished");
    }
}

async fn serve_files(files: Vec<(String, Vec<u8>)>) -> String {
    let mut app = axum::Router::new();
    for (path, bytes) in files {
        app = app.route(
            &path,
            axum::routing::get(move || async move { bytes.clone() }),
        );
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{address}")
}

async fn serve_slowly() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let address = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0_u8; 2048];
                let _ = socket.read(&mut buffer).await;
                let head = "HTTP/1.1 200 OK\r\ncontent-length: 104857600\r\n\r\n";
                if socket.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let chunk = vec![7_u8; 4096];
                for _ in 0..2_000 {
                    if socket.write_all(&chunk).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            });
        }
    });
    format!("http://{address}")
}

fn spec(fixture: &MediaFixture, origin: &str, tamper: Option<&str>) -> Value {
    let mut spec = serde_json::to_value(fixture.manifest()).expect("manifest");
    let files: Vec<Value> = fixture
        .files
        .iter()
        .map(|(path, bytes)| {
            let sha = match tamper {
                Some(target) if target == *path => "0".repeat(64),
                _ => sha256_hex(bytes),
            };
            json!({"path": path, "url": format!("{origin}/{path}"), "sha256": sha, "size": bytes.len()})
        })
        .collect();
    spec["files"] = json!(files);
    spec["background"] = json!(true);
    spec
}

async fn host(fixture: &MediaFixture) -> String {
    serve_files(
        fixture
            .files
            .iter()
            .map(|(path, bytes)| (format!("/{path}"), bytes.clone()))
            .collect(),
    )
    .await
}

fn colour_png(colour: [u8; 3]) -> String {
    use base64::Engine;
    let image = image::RgbImage::from_pixel(16, 16, image::Rgb(colour));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image)
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("encode");
    base64::engine::general_purpose::STANDARD.encode(out.into_inner())
}

fn assert_actionable(body: &Value, code: &str, action: &str) {
    assert_eq!(body["code"], code, "{body}");
    assert_eq!(body["action"], action, "{body}");
    assert!(
        body["message"].as_str().is_some_and(|m| !m.is_empty()),
        "{body}"
    );
    assert!(body["remediation_steps"].is_array(), "{body}");
    assert!(body["retryable"].is_boolean(), "{body}");
}

#[tokio::test]
async fn a_missing_caption_model_is_installed_from_the_dialog_flow_and_the_retry_succeeds() {
    let media = start(None).await;
    let payload = json!({"image": colour_png([250, 10, 10])});
    let (code, refused) = media.post("/harness/images/caption", payload.clone()).await;
    assert_eq!(code, lattice_egress::StatusCode::SERVICE_UNAVAILABLE);
    assert_actionable(
        &refused,
        "caption_model_unavailable",
        "install_caption_model",
    );
    assert_eq!(refused["error"], "caption_model_unavailable");
    assert_eq!(refused["recommended_models"][0]["kind"], "caption");
    assert!(refused["recommended_models"][0]["size_hint"].is_string());
    let (_, status) = media.get("/harness/images/caption/status").await;
    assert_eq!(status["available"], false);
    assert_eq!(status["state"], "not_installed");

    let fixture = MediaFixture::caption("tiny-caption");
    let origin = host(&fixture).await;
    let body = spec(&fixture, &origin, None);
    let (code, denied) = media
        .send(
            &media.member,
            lattice_egress::Method::POST,
            "/harness/models/setup",
            Some(body.clone()),
        )
        .await;
    assert_eq!(code, lattice_egress::StatusCode::FORBIDDEN);
    assert_actionable(&denied, "admin_required", "sign_in_as_admin");

    let (code, started) = media.post("/harness/models/setup", body).await;
    assert_eq!(code, lattice_egress::StatusCode::ACCEPTED, "{started}");
    assert_eq!(started["job"]["name"], "tiny-caption");
    let job = media.wait_for("tiny-caption").await;
    assert_eq!(job["phase"], "done", "{job}");
    assert_eq!(job["percent"], 100);
    assert_eq!(job["result"]["activated"], true);
    let dir = models_root(&media.product.data_dir).join("tiny-caption");
    assert!(!std::fs::read_dir(&dir)
        .expect("installed")
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().ends_with(".part")));

    let (code, captioned) = media.post("/harness/images/caption", payload).await;
    assert_eq!(code, lattice_egress::StatusCode::OK, "{captioned}");
    assert_eq!(captioned["caption"], "red");
    assert_eq!(captioned["model_id"], "onnx-caption:tiny-caption");
    assert_eq!(captioned["verdict"], "pass");
    let (code, green) = media
        .post(
            "/harness/images/caption",
            json!({"image": colour_png([5, 240, 5])}),
        )
        .await;
    assert_eq!(code, lattice_egress::StatusCode::OK);
    assert_eq!(green["caption"], "green");
    let (_, status) = media.get("/harness/images/caption/status").await;
    assert_eq!(status["available"], true);
    assert_eq!(status["state"], "ready");
    assert_eq!(status["resident"], true);

    let (_, modalities) = media.get("/harness/modalities").await;
    assert_eq!(modalities["search_independent"], true);
    let list = modalities["modalities"].as_array().expect("modalities");
    let state = |name: &str| {
        list.iter()
            .find(|entry| entry["modality"] == name)
            .map(|entry| entry["state"].clone())
            .expect(name)
    };
    assert_eq!(state("image_caption"), "ready");
    assert_eq!(state("bm25"), "ready");
    assert_eq!(state("text_embed"), "not_installed");

    let (code, bad) = media
        .post(
            "/harness/images/caption",
            json!({"image": "bm90IGFuIGltYWdl"}),
        )
        .await;
    assert_eq!(code, lattice_egress::StatusCode::BAD_REQUEST, "{bad}");
    let (code, both) = media.post("/harness/images/caption", json!({})).await;
    assert_eq!(code, lattice_egress::StatusCode::BAD_REQUEST);
    assert_actionable(&both, "invalid_request", "change_request");
    #[cfg(unix)]
    {
        let (code, outside) = media
            .post("/harness/images/caption", json!({"path": "/etc/hosts"}))
            .await;
        assert_eq!(code, lattice_egress::StatusCode::FORBIDDEN, "{outside}");
        assert_actionable(&outside, "sandbox_denied", "review_policy");
    }
    media.gateway.stop().await;
}

#[tokio::test]
async fn a_missing_generator_is_installed_by_recommendation_shape_and_generates_seeded_images() {
    let media = start(None).await;
    let payload = json!({"prompt": "sunrise", "size": 8, "seed": 11});
    let (code, refused) = media
        .post("/harness/images/generate", payload.clone())
        .await;
    assert_eq!(code, lattice_egress::StatusCode::SERVICE_UNAVAILABLE);
    assert_actionable(
        &refused,
        "image_gen_model_unavailable",
        "install_image_gen_model",
    );
    assert_eq!(refused["recommended_models"][0]["kind"], "image_gen");
    let (_, models) = media
        .get("/harness/models/recommended?kind=image_gen")
        .await;
    assert_eq!(models["models"][0]["id"], "sd-turbo");
    let (code, _) = media.get("/harness/models/recommended?kind=nope").await;
    assert_eq!(code, lattice_egress::StatusCode::BAD_REQUEST);

    let fixture = MediaFixture::generation("tiny-gen");
    let origin = host(&fixture).await;
    let (code, _) = media
        .post("/harness/models/setup", spec(&fixture, &origin, None))
        .await;
    assert_eq!(code, lattice_egress::StatusCode::ACCEPTED);
    let job = media.wait_for("tiny-gen").await;
    assert_eq!(job["phase"], "done", "{job}");

    let (code, first) = media
        .post("/harness/images/generate", payload.clone())
        .await;
    assert_eq!(code, lattice_egress::StatusCode::OK, "{first}");
    assert_eq!(first["seed"], 11);
    assert_eq!(first["width"], 8);
    assert_eq!(first["model_id"], "onnx-image-gen:tiny-gen");
    assert!(first["image"]
        .as_str()
        .is_some_and(|image| image.starts_with("data:image/png;base64,")));
    let (_, again) = media.post("/harness/images/generate", payload).await;
    assert_eq!(first["image"], again["image"], "same seed, same image");
    let (_, other) = media
        .post(
            "/harness/images/generate",
            json!({"prompt": "midnight", "size": 8, "seed": 11}),
        )
        .await;
    assert_ne!(first["image"], other["image"]);
    let (code, empty) = media
        .post("/harness/images/generate", json!({"prompt": "  "}))
        .await;
    assert_eq!(code, lattice_egress::StatusCode::BAD_REQUEST);
    assert_actionable(&empty, "invalid_request", "change_request");

    let router = lattice_host::gateway::harness::router(Arc::clone(&media.runtime));
    let (code, _, status) = request(
        &router,
        axum::http::Method::GET,
        "/harness/images/generate/status",
        &media.member,
        None,
        json!({}),
    )
    .await;
    assert_eq!(code, axum::http::StatusCode::OK);
    assert_eq!(status["available"], true);
    assert_eq!(status["state"], "ready");

    let slots = Arc::new(lattice_base::resource::slots::UnifiedMemorySlots::new(
        8_192, 1_024,
    ));
    let env: lattice_host::gateway::harness::retrieval_models::EnvReader = Arc::new(|_| None);
    let disabled = MediaRuntime::new(
        Arc::new(OnnxMediaLoader::new(&media.product.data_dir, env)),
        slots,
        false,
    );
    let off = HarnessRuntime::from_product(
        &media.product,
        ORIGIN,
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_media_runtime(disabled);
    let router = lattice_host::gateway::harness::router(Arc::new(off));
    let (code, _, denied) = request(
        &router,
        axum::http::Method::POST,
        "/harness/images/generate",
        &media.member,
        None,
        json!({"prompt": "sunrise", "size": 8}),
    )
    .await;
    assert_eq!(code, axum::http::StatusCode::FORBIDDEN, "{denied}");
    assert_actionable(&denied, "policy_denied", "review_policy");

    media.runtime.kill_switch().engage("test stop");
    let (code, stopped) = media
        .post(
            "/harness/images/generate",
            json!({"prompt": "sunrise", "size": 8}),
        )
        .await;
    assert_eq!(code, lattice_egress::StatusCode::CONFLICT);
    assert_actionable(&stopped, "kill_switch_engaged", "release_kill_switch");
    media.gateway.stop().await;
}

#[tokio::test]
async fn checksum_disk_and_cancel_failures_are_retryable_and_leave_nothing_behind() {
    let media = start(None).await;
    let fixture = MediaFixture::caption("bad-caption");
    let origin = host(&fixture).await;
    let (code, _) = media
        .post(
            "/harness/models/setup",
            spec(&fixture, &origin, Some("decoder_model.onnx")),
        )
        .await;
    assert_eq!(code, lattice_egress::StatusCode::ACCEPTED);
    let job = media.wait_for("bad-caption").await;
    assert_eq!(job["phase"], "failed", "{job}");
    assert_eq!(job["error"]["code"], "checksum_mismatch");
    assert_eq!(job["error"]["action"], "retry");
    assert!(!models_root(&media.product.data_dir)
        .join("bad-caption")
        .join("manifest.json")
        .exists());

    let slow = serve_slowly().await;
    let mut body = spec(&MediaFixture::caption("slow-caption"), &slow, None);
    body["files"][0]["size"] = json!(104_857_600_u64);
    let (code, started) = media.post("/harness/models/setup", body.clone()).await;
    assert_eq!(code, lattice_egress::StatusCode::ACCEPTED);
    assert_eq!(started["attached"], false);
    let (code, attached) = media.post("/harness/models/setup", body).await;
    assert_eq!(code, lattice_egress::StatusCode::ACCEPTED);
    assert_eq!(attached["attached"], true, "in-flight downloads are shared");
    for _ in 0..200 {
        let (_, progress) = media
            .get("/harness/models/setup/progress?name=slow-caption")
            .await;
        if progress["job"]["bytes_done"].as_u64().unwrap_or(0) > 0 {
            assert_eq!(progress["job"]["phase"], "downloading");
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (code, denied) = media
        .send(
            &media.member,
            lattice_egress::Method::POST,
            "/harness/models/setup/cancel",
            Some(json!({"name": "slow-caption"})),
        )
        .await;
    assert_eq!(code, lattice_egress::StatusCode::FORBIDDEN, "{denied}");
    let (_, cancelled) = media
        .post(
            "/harness/models/setup/cancel",
            json!({"name": "slow-caption"}),
        )
        .await;
    assert_eq!(cancelled["cancelled"], true);
    let job = media.wait_for("slow-caption").await;
    assert_eq!(job["phase"], "cancelled", "{job}");
    assert_eq!(job["error"]["code"], "download_cancelled");
    let leftovers = models_root(&media.product.data_dir).join("slow-caption");
    assert!(!leftovers.join("manifest.json").exists());
    let (_, none) = media
        .post("/harness/models/setup/cancel", json!({"name": "unknown"}))
        .await;
    assert_eq!(none["cancelled"], false);
    media.gateway.stop().await;

    let media = start(Some(
        SetupJobs::default().with_available_space(Arc::new(|_| Some(1))),
    ))
    .await;
    let fixture = MediaFixture::generation("no-room");
    let origin = host(&fixture).await;
    let (code, _) = media
        .post("/harness/models/setup", spec(&fixture, &origin, None))
        .await;
    assert_eq!(code, lattice_egress::StatusCode::ACCEPTED);
    let job = media.wait_for("no-room").await;
    assert_eq!(job["phase"], "failed", "{job}");
    assert_eq!(job["error"]["code"], "insufficient_disk_space");
    assert_eq!(job["error"]["action"], "free_disk_space");
    assert_eq!(job["error"]["retryable"], true);
    let mut blocking = spec(&fixture, &origin, None);
    blocking["background"] = json!(false);
    let (code, error) = media.post("/harness/models/setup", blocking).await;
    assert_eq!(code.as_u16(), 507, "{error}");
    assert_actionable(&error, "insufficient_disk_space", "free_disk_space");
    media.gateway.stop().await;
}

/// A backend elsewhere whose models carry the names of the local ones.
struct FarLoader;

impl MediaLoader for FarLoader {
    fn location(&self) -> ExecutionLocation {
        ExecutionLocation::CloudEgress
    }

    fn installed(&self, _kind: ModelKind) -> Option<(String, u64)> {
        Some(("vit".into(), 1))
    }

    fn load_captioner(&self) -> HarnessResult<Arc<dyn ImageCaptioner>> {
        Err(HarnessError::internal("the policy let a far model load"))
    }

    fn load_generator(&self) -> HarnessResult<Arc<dyn ImageGenerator>> {
        Err(HarnessError::internal("the policy let a far model load"))
    }
}

#[tokio::test]
async fn a_far_model_with_a_local_name_never_gets_the_image() {
    let media = start(None).await;
    let slots = Arc::new(lattice_base::resource::slots::UnifiedMemorySlots::new(
        8_192, 1_024,
    ));
    let runtime = HarnessRuntime::from_product(
        &media.product,
        ORIGIN,
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_media_runtime(MediaRuntime::new(Arc::new(FarLoader), slots, true));
    let router = lattice_host::gateway::harness::router(Arc::new(runtime));
    for (path, body) in [
        (
            "/harness/images/caption",
            json!({"image": colour_png([200, 10, 10])}),
        ),
        (
            "/harness/images/generate",
            json!({"prompt": "sunrise", "size": 8}),
        ),
    ] {
        let (code, _, denied) = request(
            &router,
            axum::http::Method::POST,
            path,
            &media.member,
            None,
            body,
        )
        .await;
        assert_eq!(code, axum::http::StatusCode::FORBIDDEN, "{path} {denied}");
        assert_actionable(&denied, "policy_denied", "review_policy");
    }
    media.gateway.stop().await;
}

#[tokio::test]
async fn a_configured_endpoint_that_imitates_loopback_stays_blocked() {
    let media = start(None).await;
    let egress = |model: &str| {
        ActionRequest::new(
            ProcessRole::Orchestrator,
            AutonomyMode::Strict,
            ActionKind::ModelEgress {
                model: model.into(),
                cloud: false,
                contains_sensitive: false,
            },
        )
    };
    for (base_url, allowed) in [
        ("http://127.0.0.1:80@evil.example/v1", false),
        ("https://127.evil.example/v1", false),
        ("http://192.168.0.7:8080/v1", false),
        ("http://127.0.0.1:9/v1", true),
    ] {
        std::fs::write(
            media.product.data_dir.join("cloud_provider.json"),
            json!({"mode": "api_key", "api_key": "k", "model": "onnx:m", "base_url": base_url})
                .to_string(),
        )
        .expect("provider file");
        assert!(media.runtime.router().is_some(), "{base_url}");
        assert_eq!(
            media
                .runtime
                .policy()
                .evaluate(&egress("onnx:m"))
                .is_allowed(),
            allowed,
            "{base_url}"
        );
    }
    media.gateway.stop().await;
}
