use super::*;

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
    print("version: 9270 (7ea23ddf7)")
    sys.exit(0)
if CRASH:
    print("fatal: model rejected by fake engine", file=sys.stderr)
    sys.exit(3)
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
print("argv " + json.dumps(args), flush=True)
http.server.HTTPServer(("127.0.0.1", port), Handler).serve_forever()
"#;

#[cfg(unix)]
fn fake_llama_server(dir: &Path, crash: bool) -> PathBuf {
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
    let manager =
        ServerManager::new(reqwest::Client::new()).with_log_dir(Some(dir.path().join("logs")));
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
    let anonymous = reqwest::get(format!("{base}/models"))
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
    let manager =
        ServerManager::new(reqwest::Client::new()).with_log_dir(Some(dir.path().join("logs")));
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
