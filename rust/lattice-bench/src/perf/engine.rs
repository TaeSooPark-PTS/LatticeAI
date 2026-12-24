use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::process::{Child, Command};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlamaServerSpec {
    pub binary: PathBuf,
    pub model: PathBuf,
    pub ctx: u32,
    pub extra: Vec<String>,
    pub draft: Option<PathBuf>,
    pub log: PathBuf,
    pub ready_timeout: Duration,
}

impl LlamaServerSpec {
    pub fn args(&self, port: u16) -> Vec<String> {
        let mut args = vec![
            "-m".to_string(),
            self.model.to_string_lossy().into_owned(),
            "--host".to_string(),
            "127.0.0.1".to_string(),
            "--port".to_string(),
            port.to_string(),
            "-c".to_string(),
            self.ctx.to_string(),
            "--jinja".to_string(),
            "--offline".to_string(),
        ];
        if let Some(draft) = &self.draft {
            args.push("--spec-draft-model".to_string());
            args.push(draft.to_string_lossy().into_owned());
        }
        args.extend(self.extra.iter().cloned());
        args
    }
}

pub fn validate_tuning_args(args: &[String]) -> Result<(), String> {
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--cpu-moe" | "--no-warmup" => {}
            "--verbosity" => {
                if !args.next().is_some_and(|level| level == "4") {
                    return Err("benchmark startup diagnostics require --verbosity 4".into());
                }
            }
            "--spec-type" => {
                let valid = args.next().is_some_and(|kinds| {
                    kinds.split(',').all(|kind| {
                        matches!(
                            kind,
                            "none"
                                | "draft-simple"
                                | "draft-eagle3"
                                | "draft-mtp"
                                | "ngram-simple"
                                | "ngram-map-k"
                                | "ngram-map-k4v"
                                | "ngram-mod"
                                | "ngram-cache"
                        )
                    })
                });
                if !valid {
                    return Err("--spec-type requires known speculative decoding kinds".into());
                }
            }
            "--n-cpu-moe"
            | "--spec-draft-n-max"
            | "--spec-draft-n-min"
            | "--spec-ngram-mod-n-min"
            | "--spec-ngram-mod-n-max"
            | "--spec-ngram-mod-n-match"
            | "--spec-ngram-simple-size-n"
            | "--spec-ngram-simple-size-m"
            | "--spec-ngram-simple-min-hits"
            | "--parallel"
            | "-np"
            | "-ngl"
            | "--gpu-layers"
            | "--threads"
            | "--batch-size"
            | "--ubatch-size"
            | "--cache-ram"
            | "--ctx-checkpoints"
            | "--checkpoint-every-n-tokens" => {
                args.next()
                    .and_then(|v| v.parse::<u32>().ok())
                    .ok_or_else(|| format!("{flag} requires a nonnegative integer"))?;
            }
            "-fa" | "--flash-attn" | "--reasoning" => {
                if !args
                    .next()
                    .is_some_and(|v| matches!(v.as_str(), "on" | "off" | "auto"))
                {
                    return Err(format!("{flag} requires on, off, or auto"));
                }
            }
            "-ctk" | "-ctv" | "--cache-type-k" | "--cache-type-v" => {
                if !args.next().is_some_and(|v| {
                    matches!(
                        v.as_str(),
                        "f16"
                            | "f32"
                            | "bf16"
                            | "q8_0"
                            | "q4_0"
                            | "q4_1"
                            | "q5_0"
                            | "q5_1"
                            | "iq4_nl"
                    )
                }) {
                    return Err(format!("{flag} requires a cache data type"));
                }
            }
            _ => return Err(format!("unsupported benchmark tuning flag {flag}")),
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct SpawnedEngine {
    child: Child,
    pub base_url: String,
    pub args: Vec<String>,
    pub startup_log: PathBuf,
}

impl SpawnedEngine {
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
    }
}

pub fn free_port() -> Result<u16, String> {
    let listener =
        std::net::TcpListener::bind(("127.0.0.1", 0)).map_err(|err| format!("bind: {err}"))?;
    listener
        .local_addr()
        .map(|addr| addr.port())
        .map_err(|err| format!("local_addr: {err}"))
}

pub async fn spawn_llama_server(
    spec: &LlamaServerSpec,
    key: &str,
    slots: Option<&Path>,
) -> Result<SpawnedEngine, String> {
    validate_tuning_args(&spec.extra)?;
    let port = free_port()?;
    let mut args = spec.args(port);
    if let Some(dir) = slots {
        args.extend([
            "--slot-save-path".into(),
            dir.to_string_lossy().into_owned(),
            "--parallel".into(),
            "1".into(),
            "--cache-ram".into(),
            "0".into(),
        ]);
    }
    if let Some(parent) = spec.log.parent() {
        std::fs::create_dir_all(parent).map_err(|err| format!("log dir: {err}"))?;
    }
    let log_path = spec.log.with_file_name(format!(
        "llama-server-{}-{port}.log",
        super::runner::now_ms()
    ));
    let log = std::fs::File::create_new(&log_path).map_err(|err| format!("log file: {err}"))?;
    let log_err = log.try_clone().map_err(|err| format!("log file: {err}"))?;
    let child = Command::new(&spec.binary)
        .args(&args)
        .env("LLAMA_API_KEY", key)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(log_err))
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| format!("spawn {}: {err}", spec.binary.display()))?;
    let mut engine = SpawnedEngine {
        child,
        base_url: format!("http://127.0.0.1:{port}"),
        args,
        startup_log: log_path.clone(),
    };
    wait_ready(&mut engine, spec.ready_timeout, &log_path).await?;
    Ok(engine)
}

async fn wait_ready(
    engine: &mut SpawnedEngine,
    timeout: Duration,
    log: &Path,
) -> Result<(), String> {
    let http = HttpClientSpec::new(HttpPurpose::LocalService)
        .bypass_proxy()
        .refuse_redirects()
        .timeout(Duration::from_secs(2))
        .build()
        .map_err(|err| format!("http client: {err}"))?;
    let url = format!("{}/health", engine.base_url);
    let started = Instant::now();
    while started.elapsed() < timeout {
        if let Ok(Some(status)) = engine.child.try_wait() {
            return Err(format!(
                "engine exited during load ({status}); see {}",
                log.display()
            ));
        }
        if let Ok(response) = http.get(&url).send().await {
            if response.status().is_success() {
                return Ok(());
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Err(format!(
        "engine not ready after {}s; see {}",
        timeout.as_secs(),
        log.display()
    ))
}

pub async fn binary_version(binary: &Path) -> Option<String> {
    let output = Command::new(binary)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    parse_version(&text)
}

pub fn parse_version(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("version:"))
        .map(|rest| rest.trim().to_string())
        .filter(|value| !value.is_empty())
}
