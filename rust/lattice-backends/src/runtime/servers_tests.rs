use super::*;

fn roomy_host() -> HardwareProbe {
    Arc::new(|model_dir| {
        let mut hw = lattice_sys::detect_for(Some(model_dir));
        let gib = 1u64 << 30;
        hw.memory.total = 64 * gib;
        hw.memory.available = Some(48 * gib);
        hw.memory.gpu_working_set_limit = hw.memory.gpu_working_set_limit.map(|_| 48 * gib);
        hw.memory.container_limit = None;
        hw
    })
}

fn host(os: &'static str, arch: &'static str, ram_gb: f64) -> HostFacts {
    HostFacts {
        os,
        arch,
        ram_gb,
        available_ram_gb: None,
    }
}

#[test]
fn support_follows_the_platform_rules() {
    let mac = host("macos", "aarch64", 32.0);
    let intel = host("macos", "x86_64", 32.0);
    let windows = host("windows", "x86_64", 32.0);
    assert!(engine_support("local_mlx", &mac).0);
    assert!(!engine_support("local_mlx", &intel).0);
    assert!(!engine_support("omlx", &windows).0);
    assert!(!engine_support("vllm", &windows).0);
    assert!(!engine_support("vllm", &intel).0);
    assert!(engine_support("ollama", &windows).0);
}

#[test]
fn omlx_memory_guard_tightens_on_small_hosts() {
    let env = |_: &str| None;
    let small = omlx_args(8000, &host("macos", "aarch64", 16.0), Path::new("/h"), &env);
    assert!(small
        .windows(2)
        .any(|pair| pair[0] == "--memory-guard" && pair[1] == "safe"));
    assert!(small
        .windows(2)
        .any(|pair| pair[0] == "--hot-cache-max-size" && pair[1] == "0"));
    let big = omlx_args(8000, &host("macos", "aarch64", 64.0), Path::new("/h"), &env);
    assert!(big
        .windows(2)
        .any(|pair| pair[0] == "--memory-guard" && pair[1] == "balanced"));
    assert!(big
        .windows(2)
        .any(|pair| pair[0] == "--max-concurrent-requests" && pair[1] == "4"));
}

#[test]
fn lmstudio_keys_match_exactly_then_fuzzily() {
    let models = vec![
        json!({"key": "qwen3.5-9b-instruct", "display_name": "Qwen"}),
        json!({"key": "google/gemma-4-e4b", "display_name": "Gemma 4 E4B"}),
    ];
    assert_eq!(
        find_lmstudio_key("google/gemma-4-e4b", &models).as_deref(),
        Some("google/gemma-4-e4b")
    );
    assert_eq!(
        find_lmstudio_key("Qwen/Qwen3.5-9B-GGUF", &models).as_deref(),
        Some("qwen3.5-9b-instruct")
    );
    assert_eq!(find_lmstudio_key("nothing", &models), None);
}

#[test]
fn path_lookup_requires_absolute_directories() {
    let dir = tempfile::tempdir().expect("dir");
    let binary = dir
        .path()
        .join(if cfg!(windows) { "tool.exe" } else { "tool" });
    std::fs::write(&binary, b"").expect("file");
    let joined =
        std::env::join_paths([PathBuf::from("relative"), dir.path().to_path_buf()]).expect("join");
    assert_eq!(find_on_path("tool", joined.to_str()), Some(binary));
    assert_eq!(find_on_path("tool", Some("relative")), None);
}

#[test]
fn lmstudio_native_base_drops_the_v1_suffix() {
    let env = |key: &str| (key == "LMSTUDIO_BASE_URL").then(|| "http://h:9/v1".to_string());
    assert_eq!(lmstudio_native_base(&env), "http://h:9");
}

const FAKE_SERVER: &str = r#"#!/usr/bin/env python3
import http.server, json, os, sys, time
args = sys.argv[1:]
if "--help" in args:
    sys.stdout.write(open(HELP_PATH).read())
    sys.exit(0)
if "--version" in args:
    print("version: 1.1.1 (build 12977, commit 1579b0254)")
    sys.exit(0)
if CRASH:
    print("fatal: model rejected by fake engine", file=sys.stderr)
    sys.exit(3)
if MMPROJ_CRASH and "--mmproj" in args:
    print("mtmd_init_from_file: error: load_hparams: unknown projector type: muse-glimmer-1.5", file=sys.stderr, flush=True)
    sys.exit(1)
value = lambda flag: args[args.index(flag) + 1]
port = int(value("--port"))
alias = value("--alias")
key = os.environ.get("LLAMA_API_KEY", "")
start = time.time()
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        sys.stderr.write("request " + self.path + chr(10))
    def reply(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def do_GET(self):
        if self.path == "/health":
            ready = time.time() - start > 0.6
            return self.reply(200 if ready else 503, {"status": "ok" if ready else "loading"})
        if self.headers.get("Authorization") != "Bearer " + key:
            return self.reply(401, {"error": "unauthorized"})
        if self.path == "/v1/models":
            return self.reply(200, {"data": [{"id": alias}]})
        self.reply(404, {})
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", "0"))))
        said = json.dumps(body)
        once = os.path.join(os.path.dirname(os.path.abspath(sys.argv[0])), "crashed")
        if "always crash" in said or ("crash once" in said and not os.path.exists(once)):
            open(once, "w").close()
            os._exit(9)
        if body.get("stream"):
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            piece = json.dumps({"choices": [{"delta": {"content": "half "}}]})
            self.wfile.write(("data: " + piece + chr(10) + chr(10)).encode())
            self.wfile.flush()
            if "crash midway" in said:
                time.sleep(0.2)
                os._exit(9)
            self.wfile.write(("data: [DONE]" + chr(10) + chr(10)).encode())
            return
        if "image_url" in said:
            if "slowly" in said:
                time.sleep(1.5)
            sent = body["messages"][1]["content"]
            answer = "saw " + sent[0]["image_url"]["url"] + " for " + sent[1]["text"]
            return self.reply(200, {"choices": [{"message": {"content": answer}}]})
        self.reply(200, {"choices": [{"message": {"content": "answer from " + str(os.getpid())}}]})
print("argv " + json.dumps(args), flush=True)
http.server.HTTPServer(("127.0.0.1", port), Handler).serve_forever()
"#;

#[cfg(unix)]
pub(crate) fn fake_llama_server(dir: &Path, crash: bool) -> PathBuf {
    fake_llama_server_with(dir, crash, false)
}

#[cfg(unix)]
fn fake_llama_server_with(dir: &Path, crash: bool, mmproj_crash: bool) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    let script = bin.join("llama-server");
    let help = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/llama_server/help-9270.txt"
    );
    let body = FAKE_SERVER
        .replace("HELP_PATH", &format!("{help:?}"))
        .replace("MMPROJ_CRASH", if mmproj_crash { "True" } else { "False" })
        .replace("CRASH:", if crash { "True:" } else { "False:" });
    std::fs::write(&script, body).expect("script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    bin
}

#[cfg(unix)]
#[tokio::test]
async fn llamacpp_launches_on_a_private_port_with_a_per_run_key() {
    let dir = tempfile::tempdir().expect("dir");
    let bin = fake_llama_server(dir.path(), false);
    let models = dir.path().join("model");
    std::fs::create_dir_all(&models).expect("models");
    std::fs::write(models.join("tiny-Q4_K_M.gguf"), b"gguf").expect("gguf");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let home = dir.path().join("home");
    let manager = ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_log_dir(Some(dir.path().join("logs")))
    .with_hardware(roomy_host());
    let published = manager.published();
    let env = move |key: &str| match key {
        "PATH" => Some(path.clone()),
        "LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS" => Some("20".into()),
        other => published.get(other),
    };
    let binaries = Binaries {
        home: &home,
        env: &env,
    };
    let report = manager
        .ensure_llamacpp(&binaries, "tiny", &models, 16.0)
        .await
        .expect("launch");
    assert_eq!(report["engine"]["source"], "external");
    assert_eq!(report["engine"]["matches_pin"], true);
    let port = report["port"].as_u64().expect("port");
    assert_ne!(port, 8080);
    let args: Vec<String> = serde_json::from_value(report["args"].clone()).expect("args");
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "--port" && pair[1] == port.to_string()));
    assert!(args
        .windows(2)
        .any(|pair| pair[0] == "--host" && pair[1] == "127.0.0.1"));
    assert!(!args.iter().any(|arg| arg == "--api-key"));
    let base = manager
        .published()
        .get(LLAMACPP_BASE_URL_ENV)
        .expect("base");
    assert_eq!(base, format!("http://127.0.0.1:{port}/v1"));
    let key = manager.published().get(LLAMACPP_API_KEY_ENV).expect("key");
    assert_eq!(key.len(), 64);
    let anonymous = lattice_egress::http_client::HttpClientSpec::new(
        lattice_egress::http_client::HttpPurpose::LocalService,
    )
    .build()
    .expect("client")
    .get(format!("{base}/models"))
    .send()
    .await
    .expect("anonymous");
    assert_eq!(anonymous.status(), 401);
    assert_eq!(
        manager.served_models("llamacpp", &env).await,
        vec!["tiny".to_string()]
    );
    let again = manager
        .ensure_llamacpp(&binaries, "tiny", &models, 16.0)
        .await
        .expect("reuse");
    assert_eq!(again["reused"], true);
    let log =
        std::fs::read_to_string(dir.path().join("logs").join("llama-server.log")).expect("log");
    assert!(log.contains("argv"));
    assert!(!log.contains(&key));
    let (one, two) = tokio::join!(
        manager.ensure_llamacpp(&binaries, "one", &models, 16.0),
        manager.ensure_llamacpp(&binaries, "two", &models, 16.0)
    );
    let first = one.unwrap();
    let second = two.unwrap();
    let latest = manager.served_models("llamacpp", &env).await;
    assert!(latest == ["one"] || latest == ["two"]);
    let old = if latest == ["one"] { second } else { first };
    let old_port = u16::try_from(old["port"].as_u64().unwrap()).unwrap();
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", old_port))
        .await
        .is_err());
    assert!(manager.release("llamacpp").await.expect("release"));
    assert!(manager.published().get(LLAMACPP_BASE_URL_ENV).is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn llamacpp_reports_an_engine_that_exits_while_loading() {
    let dir = tempfile::tempdir().expect("dir");
    let bin = fake_llama_server(dir.path(), true);
    let models = dir.path().join("model");
    std::fs::create_dir_all(&models).expect("models");
    std::fs::write(models.join("tiny.gguf"), b"gguf").expect("gguf");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let home = dir.path().join("home");
    let manager = ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_log_dir(Some(dir.path().join("logs")))
    .with_hardware(roomy_host());
    let env = move |key: &str| (key == "PATH").then(|| path.clone());
    let binaries = Binaries {
        home: &home,
        env: &env,
    };
    let started = Instant::now();
    let error = manager
        .ensure_llamacpp(&binaries, "tiny", &models, 16.0)
        .await
        .expect_err("crash");
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(error.status, 500);
    assert!(
        error.detail.contains("model rejected by fake engine"),
        "{}",
        error.detail
    );
    assert!(manager.running("llamacpp").await.is_none());
    assert!(manager.published().get(LLAMACPP_BASE_URL_ENV).is_none());
}

#[test]
fn readiness_timeouts_accept_only_positive_seconds() {
    assert_eq!(ready_timeout(None), Duration::from_secs(600));
    assert_eq!(ready_timeout(Some(" 30 ".into())), Duration::from_secs(30));
    assert_eq!(ready_timeout(Some("0".into())), Duration::from_secs(600));
    assert_eq!(ready_timeout(Some("soon".into())), Duration::from_secs(600));
    assert_eq!(
        parse_version("version: 9270 (7ea23ddf7)\nbuilt with x").as_deref(),
        Some("9270 (7ea23ddf7)")
    );
    assert_eq!(parse_version("nothing"), None);
    assert_ne!(random_key().expect("a"), random_key().expect("b"));
    assert_ne!(free_loopback_port().expect("port"), 0);
}

fn synthetic_gguf(layers: u32, tensor_elems: &[u64], dtype: u32) -> Vec<u8> {
    let mut buf = Vec::new();
    let push_str = |out: &mut Vec<u8>, s: &str| {
        out.extend_from_slice(&(s.len() as u64).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    };
    let push_kv_u32 = |out: &mut Vec<u8>, k: &str, v: u32| {
        push_str(out, k);
        out.extend_from_slice(&4u32.to_le_bytes());
        out.extend_from_slice(&v.to_le_bytes());
    };
    let push_kv_str = |out: &mut Vec<u8>, k: &str, v: &str| {
        push_str(out, k);
        out.extend_from_slice(&8u32.to_le_bytes());
        push_str(out, v);
    };
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&1u64.to_le_bytes());
    buf.extend_from_slice(&6u64.to_le_bytes());
    push_kv_str(&mut buf, "general.architecture", "qwen3");
    push_kv_u32(&mut buf, "qwen3.block_count", layers);
    push_kv_u32(&mut buf, "qwen3.context_length", 32_768);
    push_kv_u32(&mut buf, "qwen3.embedding_length", 2048);
    push_kv_u32(&mut buf, "qwen3.attention.head_count", 16);
    push_kv_u32(&mut buf, "qwen3.attention.head_count_kv", 4);
    push_str(&mut buf, "blk.0.ffn_up.weight");
    buf.extend_from_slice(&(tensor_elems.len() as u32).to_le_bytes());
    for dim in tensor_elems {
        buf.extend_from_slice(&dim.to_le_bytes());
    }
    buf.extend_from_slice(&dtype.to_le_bytes());
    buf.extend_from_slice(&0u64.to_le_bytes());
    buf
}

#[cfg(unix)]
#[tokio::test]
async fn llamacpp_launch_uses_manifest_and_fit_planner_for_valid_gguf() {
    let dir = tempfile::tempdir().expect("dir");
    let bin = fake_llama_server(dir.path(), false);
    let models = dir.path().join("model");
    std::fs::create_dir_all(&models).expect("models");
    let gguf = synthetic_gguf(32, &[4096, 4096, 200], 12);
    std::fs::write(models.join("qwen3-4b-Q4_K_M.gguf"), gguf).expect("gguf");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let home = dir.path().join("home");
    let manager = ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_log_dir(Some(dir.path().join("logs")))
    .with_hardware(roomy_host());
    let published = manager.published();
    let env = move |key: &str| match key {
        "PATH" => Some(path.clone()),
        "LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS" => Some("20".into()),
        other => published.get(other),
    };
    let binaries = Binaries {
        home: &home,
        env: &env,
    };
    let report = manager
        .ensure_llamacpp(&binaries, "qwen3-4b", &models, 16.0)
        .await
        .expect("fit launch");
    assert!(report["fit_plan"].is_object());
    assert!(!report["explanation"]["en"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    assert!(!report["explanation"]["ko"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    assert!(manager.release("llamacpp").await.expect("release"));
}

#[cfg(unix)]
#[tokio::test]
async fn llamacpp_launch_refuses_oversized_gguf_before_spawning() {
    let dir = tempfile::tempdir().expect("dir");
    let bin = fake_llama_server(dir.path(), true);
    let models = dir.path().join("model");
    std::fs::create_dir_all(&models).expect("models");
    let oversized = synthetic_gguf(64, &[16_384, 16_384, 80], 1);
    std::fs::write(models.join("giant-70b-F16.gguf"), oversized).expect("gguf");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let home = dir.path().join("home");
    let manager = ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_log_dir(Some(dir.path().join("logs")));
    let env = move |key: &str| (key == "PATH").then(|| path.clone());
    let binaries = Binaries {
        home: &home,
        env: &env,
    };
    let err = manager
        .ensure_llamacpp(&binaries, "giant-70b", &models, 8.0)
        .await
        .expect_err("refused");
    assert_eq!(err.status, 422);
    let structured = err.structured.expect("structured refusal");
    assert_eq!(structured["code"], "model_too_large");
    assert_eq!(structured["capability"], "model_fit");
    assert_eq!(structured["explanation"], structured["explanation"].clone());
    assert!(!structured["explanation"]["en"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    assert!(!structured["explanation"]["ko"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    assert!(structured["recommended_models"]
        .as_array()
        .is_some_and(|list| !list.is_empty()));
    assert!(manager.running("llamacpp").await.is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn an_unknown_projector_is_cached_and_the_engine_retries_once_as_text_only() {
    let dir = tempfile::tempdir().expect("dir");
    let bin = fake_llama_server_with(dir.path(), false, true);
    let models = dir.path().join("model");
    std::fs::create_dir_all(&models).expect("models");
    std::fs::write(models.join("Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"), b"gguf").expect("gguf");
    std::fs::write(
        models.join("mmproj-Muse-Glimmer-1.5-30B-INT4.gguf"),
        b"mmproj",
    )
    .expect("mmproj");
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let home = dir.path().join("home");
    let runtime_dir = dir.path().join("runtime");
    let manager = ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .expect("client"),
    )
    .with_runtime_dir(Some(runtime_dir.clone()))
    .with_hardware(roomy_host());
    let published = manager.published();
    let env = move |key: &str| match key {
        "PATH" => Some(path.clone()),
        "LATTICEAI_LLAMACPP_READY_TIMEOUT_SECS" => Some("20".into()),
        other => published.get(other),
    };
    let binaries = Binaries {
        home: &home,
        env: &env,
    };
    let report = manager
        .ensure_llamacpp(&binaries, "muse", &models, 32.0)
        .await
        .expect("text-only retry");
    assert_eq!(report["multimodal"]["status"], "engine_upgrade_required");
    assert!(report["plan"]["mmproj"].is_null());
    let args: Vec<String> = serde_json::from_value(report["args"].clone()).expect("args");
    assert!(!args.iter().any(|arg| arg == "--mmproj" || arg == "-mm"));
    assert!(report["speculative"].is_object());
    assert!(report["log"].is_null());
    let cache = std::fs::read_to_string(runtime_dir.join("mmproj_compat.json")).expect("cache");
    assert!(cache.contains("incompatible"), "{cache}");
    assert!(cache.contains("unknown projector type"), "{cache}");
    assert!(manager.release("llamacpp").await.expect("release"));

    let again = manager
        .ensure_llamacpp(&binaries, "muse", &models, 32.0)
        .await
        .expect("cached text-only launch");
    assert_eq!(again["multimodal"]["status"], "engine_upgrade_required");
    assert!(again["plan"]["mmproj"].is_null());
    let facts = manager.llama_engine_facts(&binaries).expect("facts");
    assert_eq!(facts.kind, "external");
    assert!(!facts.supports_dflash2);
    assert!(manager.release("llamacpp").await.expect("release"));
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_during_slot_preservation_does_not_orphan_the_child() {
    let manager = ServerManager::new(
        lattice_egress::http_client::HttpClientSpec::new(
            lattice_egress::http_client::HttpPurpose::LocalService,
        )
        .build()
        .unwrap(),
    );
    manager
        .spawn("llamacpp", Path::new("/bin/sleep"), &["30".into()], &[])
        .await
        .unwrap();
    let child = manager.processes.lock().await.remove("llamacpp").unwrap();
    let pid = child.id().unwrap().to_string();
    let (entered, keeping) = tokio::sync::oneshot::channel();
    let stop = tokio::spawn(ServerManager::terminate("llamacpp", child, async move {
        entered.send(()).unwrap();
        std::future::pending().await
    }));
    keeping.await.unwrap();
    stop.abort();
    assert!(stop.await.unwrap_err().is_cancelled());
    let started = Instant::now();
    loop {
        let status = std::process::Command::new("/bin/ps")
            .args(["-o", "stat=", "-p", &pid])
            .output()
            .unwrap();
        if status.stdout.is_empty() || status.stdout.starts_with(b"Z") {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(4));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
