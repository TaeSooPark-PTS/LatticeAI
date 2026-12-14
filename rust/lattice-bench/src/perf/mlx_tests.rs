use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::routing::post;
use axum::Router;
use serde_json::{json, Value};

use super::cli::{parse, Command};
use super::client::{mlx_frame_chunk, ChatClient, Protocol, SampleOptions, MLX_WORKER_KIND};
use super::runner::{run, EngineChoice, RunConfig};
use super::schema::Conditions;
use super::workloads::WorkloadKind;

fn options(prompt_cache: bool) -> SampleOptions {
    SampleOptions {
        temperature: 0.0,
        seed: 3,
        max_tokens: 8,
        thinking: None,
        prompt_cache,
    }
}

#[test]
fn the_engine_kind_selects_the_worker_protocol() {
    assert_eq!(Protocol::for_kind(MLX_WORKER_KIND), Protocol::MlxWorker);
    assert_eq!(Protocol::for_kind("openai-compatible"), Protocol::OpenAi);
}

#[test]
fn worker_frames_become_completion_chunks() {
    let text = mlx_frame_chunk(&json!({"text": "hi"}));
    assert_eq!(text["choices"][0]["delta"]["content"], "hi");
    let done = mlx_frame_chunk(&json!({"metrics": {
        "prompt_tokens": 120,
        "cached_tokens": 100,
        "generation_tokens": 7,
        "finish_reason": "length",
    }}));
    assert_eq!(done["choices"][0]["finish_reason"], "length");
    assert_eq!(done["usage"]["prompt_tokens"], 120);
    assert_eq!(done["usage"]["completion_tokens"], 7);
    assert_eq!(done["usage"]["prompt_tokens_details"]["cached_tokens"], 100);
    let unfinished = mlx_frame_chunk(&json!({"metrics": {}}));
    assert_eq!(unfinished["choices"][0]["finish_reason"], "stop");
    let error = json!({"error": "boom"});
    assert_eq!(mlx_frame_chunk(&error), error);
}

#[test]
fn bodies_carry_the_prompt_cache_switch() {
    let client =
        ChatClient::new("http://127.0.0.1:9", "m", None, Duration::from_secs(1)).expect("client");
    let messages = [json!({"role": "user", "content": "x"})];
    assert_eq!(
        client.body(&messages, options(false))["cache_prompt"],
        false
    );
    let mlx = client.mlx_body(&messages, options(false));
    assert_eq!(mlx["model_id"], "m");
    assert_eq!(mlx["prompt_cache"], false);
    assert_eq!(mlx["messages"][0]["content"], "x");
    assert_eq!(
        client.mlx_body(&messages, options(true))["prompt_cache"],
        true
    );
}

#[test]
fn the_cli_parses_the_prompt_cache_switch() {
    let cwd = std::path::Path::new("/tmp");
    let env = |_: &str| None;
    let base = |extra: &[&str]| {
        let mut args = vec![
            "run",
            "--base-url",
            "http://127.0.0.1:8",
            "--engine-kind",
            MLX_WORKER_KIND,
        ];
        args.extend_from_slice(extra);
        parse(args.into_iter().map(String::from).collect(), cwd, &env)
    };
    let Ok(Command::Run(config)) = base(&["--prompt-cache", "off"]) else {
        panic!("run");
    };
    assert!(!config.options.prompt_cache);
    let Ok(Command::Run(config)) = base(&[]) else {
        panic!("run");
    };
    assert!(config.options.prompt_cache);
    assert!(base(&["--prompt-cache", "maybe"]).is_err());
}

#[test]
fn conditions_only_record_a_disabled_prompt_cache() {
    let conditions = Conditions {
        repetitions: 1,
        temperature: 0.0,
        seed: 1,
        max_tokens: 4,
        thinking: None,
        session_nonce: None,
        prompt_cache: true,
        ballast_bytes: 0,
        notes: vec![],
    };
    let on = serde_json::to_value(&conditions).expect("on");
    assert!(on.get("prompt_cache").is_none());
    let off = serde_json::to_value(Conditions {
        prompt_cache: false,
        ..conditions
    })
    .expect("off");
    assert_eq!(off["prompt_cache"], false);
    let restored: Conditions = serde_json::from_value(on).expect("restore");
    assert!(restored.prompt_cache);
}

#[tokio::test]
async fn a_worker_run_measures_multi_turn_reuse_from_worker_metrics() {
    let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
    let log = Arc::clone(&seen);
    let app = Router::new().route(
        "/mlx/stream",
        post(
            move |headers: axum::http::HeaderMap, body: axum::Json<Value>| {
                let log = Arc::clone(&log);
                async move {
                    let token = headers
                        .get("x-lattice-worker-token")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let mut calls = log.lock().unwrap_or_else(|e| e.into_inner());
                    let first = calls.is_empty();
                    calls.push(json!({"token": token, "body": body.0}));
                    let turns = body.0["messages"].as_array().map(Vec::len).unwrap_or(0) as u64;
                    let prompt = turns * 30;
                    let cached = if first || body.0["prompt_cache"] == false {
                        0
                    } else {
                        prompt - 30
                    };
                    let frames = [
                        json!({"text": "ok"}),
                        json!({"metrics": {"prompt_tokens": prompt, "cached_tokens": cached, "generation_tokens": 2, "finish_reason": "stop"}}),
                    ];
                    let mut text = String::new();
                    for frame in frames {
                        text.push_str(&format!("data: {frame}\n\n"));
                    }
                    text.push_str("data: [DONE]\n\n");
                    ([("content-type", "text/event-stream")], text)
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let out = tempfile::tempdir().expect("out");
    let config = RunConfig {
        engine: EngineChoice::Url {
            base_url: format!("http://{addr}"),
            kind: MLX_WORKER_KIND.into(),
        },
        model_id: "mlx/model".into(),
        model_file: None,
        expected_sha256: None,
        draft_sha256: None,
        workloads: vec![WorkloadKind::MultiTurnChat],
        repetitions: 1,
        options: options(true),
        ballast_bytes: 0,
        out_dir: out.path().to_path_buf(),
        api_key: Some("secret".into()),
        request_timeout: Duration::from_secs(10),
        measure_bandwidth: false,
        notes: vec![],
        session_nonce: Some("fixed".into()),
    };
    let (report, _path) = run(&config).await.expect("report");
    let chat = &report.workloads[0];
    assert!(chat.runs[0].error.is_none());
    assert!(chat.summary.warm_reuse_ratio.expect("reuse").median > 0.5);
    assert!(report.conditions.prompt_cache);
    let calls = seen.lock().unwrap_or_else(|e| e.into_inner());
    assert!(calls.iter().all(|call| call["token"] == "secret"
        && call["body"]["model_id"] == "mlx/model"
        && call["body"]["prompt_cache"] == true));
}
