use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::routing::post;
use axum::Router;
use serde_json::{json, Value};

use super::ballast::Ballast;
use super::cli::{default_out_dir, parse, Command};
use super::client::{SampleOptions, StreamState};
use super::engine::{parse_version, LlamaServerSpec};
use super::runner::{plan_hash, report_path, run, EngineChoice, RunConfig};
use super::schema::*;
use super::stats::{quantile, Stat};
use super::workloads::{filler_text, WorkloadKind, CHAT_TURNS};

fn no_env(_: &str) -> Option<String> {
    None
}

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

#[test]
fn stat_reports_median_and_quartiles() {
    let stat = Stat::of(&[5.0, 1.0, 3.0, 2.0, 4.0, f64::NAN]).unwrap();
    assert_eq!(stat.n, 5);
    assert_eq!(stat.median, 3.0);
    assert_eq!(stat.p25, 2.0);
    assert_eq!(stat.p75, 4.0);
    assert_eq!((stat.min, stat.max), (1.0, 5.0));
    assert_eq!(stat.iqr(), 2.0);
    assert!(Stat::of(&[]).is_none());
    assert_eq!(quantile(&[1.0, 2.0], 0.5), 1.5);
    assert_eq!(quantile(&[7.0], 0.9), 7.0);
}

#[test]
fn utc_date_matches_the_civil_calendar() {
    assert_eq!(utc_date(0), "1970-01-01");
    assert_eq!(utc_date(951_782_400_000), "2000-02-29");
    assert_eq!(utc_date(1_796_309_622_000), "2026-12-03");
}

fn chunk(content: &str) -> Value {
    json!({"choices": [{"index": 0, "delta": {"content": content}, "finish_reason": null}], "system_fingerprint": "b9270-7ea23ddf7"})
}

#[test]
fn stream_state_prefers_engine_timings() {
    let mut state = StreamState::default();
    state.feed(&json!({"choices": [{"delta": {"role": "assistant"}}]}), 5.0);
    state.feed(&chunk("Hel"), 40.0);
    state.feed(&chunk("lo"), 45.0);
    state.feed(
        &json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
        50.0,
    );
    state.feed(&json!({"choices": [], "usage": {"prompt_tokens": 100, "completion_tokens": 9, "prompt_tokens_details": {"cached_tokens": 80}}, "timings": {"cache_n": 80, "prompt_n": 20, "prompt_ms": 10.0, "predicted_n": 9, "predicted_ms": 30.0}}), 51.0);
    let turn = state.finish(3, 60.0).unwrap();
    assert_eq!(turn.text, "Hello");
    assert_eq!(turn.engine_build.as_deref(), Some("b9270-7ea23ddf7"));
    let sample = turn.sample;
    assert_eq!(sample.step, 3);
    assert_eq!(sample.source, TimingSource::Engine);
    assert_eq!(
        (
            sample.prompt_tokens,
            sample.cached_tokens,
            sample.prefill_tokens
        ),
        (100, Some(80), 20)
    );
    assert_eq!(sample.ttft_ms, 40.0);
    assert_eq!(sample.reuse_ratio(), Some(0.8));
    assert_eq!(sample.prefill_tps(), Some(2000.0));
    assert_eq!(sample.decode_tps(), Some(300.0));
    assert_eq!(sample.finish.as_deref(), Some("stop"));
}

#[test]
fn stream_state_falls_back_to_client_timing() {
    let mut state = StreamState::default();
    state.feed(
        &json!({"choices": [{"delta": {"reasoning_content": "thinking"}}]}),
        12.0,
    );
    state.feed(&chunk("ok"), 20.0);
    state.feed(
        &json!({"choices": [], "usage": {"prompt_tokens": 50, "completion_tokens": 4}}),
        30.0,
    );
    state.feed(&json!({"choices":[{"finish_reason":"stop"}]}), 32.0);
    let sample = state.finish(0, 52.0).unwrap().sample;
    assert_eq!(sample.source, TimingSource::Client);
    assert_eq!(sample.ttft_ms, 12.0);
    assert_eq!(sample.prefill_tokens, 50);
    assert_eq!(sample.decode_ms, Some(40.0));
    assert_eq!(sample.prefill_tps(), None);
    assert_eq!(sample.decode_tps(), Some(75.0));
    assert!(StreamState::default().finish(0, 9.0).is_err());
}

fn sample(step: u32, ttft: f64, cached: u64) -> StepSample {
    StepSample {
        quality: None,
        action_parsed: None,
        action_latency_ms: None,
        step,
        prompt_tokens: 100,
        cached_tokens: Some(cached),
        prefill_tokens: 100 - cached,
        prefill_ms: Some(10.0),
        ttft_ms: ttft,
        decode_tokens: 10,
        decode_ms: Some(100.0),
        total_ms: ttft + 100.0,
        source: TimingSource::Engine,
        finish: None,
        draft_tokens: None,
        draft_accepted: None,
        output_sha256: None,
        prompt_sha256: None,
    }
}

#[test]
fn warm_summary_measures_repeated_turns_in_every_session() {
    let runs = vec![
        RunResult {
            slot: None,
            repetition: 0,
            cold: true,
            steps: vec![sample(0, 900.0, 0), sample(1, 50.0, 90)],
            error: None,
        },
        RunResult {
            slot: None,
            repetition: 1,
            cold: false,
            steps: vec![sample(0, 300.0, 0), sample(1, 40.0, 80)],
            error: None,
        },
    ];
    let summary = WorkloadSummary::from_runs(&runs);
    assert_eq!(summary.ttft_ms.unwrap().n, 4);
    let warm = summary.warm_ttft_ms.unwrap();
    assert_eq!((warm.n, warm.median), (2, 45.0));
    assert_eq!(summary.warm_reuse_ratio.unwrap().median, (0.9 + 0.8) / 2.0);
    assert_eq!(summary.decode_tps.unwrap().median, 100.0);
}

#[test]
fn cli_parses_a_url_run_with_defaults() {
    let cwd = Path::new("/tmp/nowhere");
    let Command::Run(config) = parse(
        args("run --base-url http://127.0.0.1:9 --model-id m --workloads w1"),
        cwd,
        &no_env,
    )
    .unwrap() else {
        panic!("expected run");
    };
    assert_eq!(
        config.engine,
        EngineChoice::Url {
            base_url: "http://127.0.0.1:9".into(),
            kind: "openai-compatible".into()
        }
    );
    assert_eq!(config.workloads, vec![WorkloadKind::MultiTurnChat]);
    assert_eq!(config.repetitions, 3);
    assert_eq!(config.options.temperature, 0.0);
    assert_eq!(config.out_dir, cwd.join("output").join("perf"));
    assert!(config.measure_bandwidth);
}

#[test]
fn cli_builds_a_llama_server_spec() {
    let cwd = Path::new("/tmp/nowhere");
    let Command::Run(config) = parse(
        args("run --llama-server /bin/llama-server --model-file /m/qwen.gguf --ctx 4096 --engine-arg -fa --engine-arg on --workloads prefill --prefill-tokens 512 --ballast-gib 0.5 --model-sha256 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --note hello"),
        cwd,
        &no_env,
    )
    .unwrap() else {
        panic!("expected run");
    };
    let EngineChoice::LlamaServer(spec) = &config.engine else {
        panic!("expected llama-server");
    };
    assert_eq!(spec.ctx, 4096);
    assert_eq!(spec.extra, vec!["-fa".to_string(), "on".to_string()]);
    assert_eq!(config.model_id, "qwen");
    assert_eq!(
        config.workloads,
        vec![WorkloadKind::Prefill { tokens: 512 }]
    );
    assert_eq!(config.ballast_bytes, 1 << 29);
    assert!(config.expected_sha256.is_some());
    assert_eq!(config.notes, vec!["hello".to_string()]);
    let argv = spec.args(4242);
    assert!(argv.windows(2).any(|pair| pair == ["--port", "4242"]));
    assert!(argv.windows(2).any(|pair| pair == ["--host", "127.0.0.1"]));
    assert!(argv.contains(&"--jinja".to_string()));
}

#[test]
fn cli_rejects_ambiguous_or_incomplete_runs() {
    let cwd = Path::new("/tmp");
    assert!(parse(args("run"), cwd, &no_env).is_err());
    assert!(parse(
        args("run --base-url x --llama-server y --model-file z"),
        cwd,
        &no_env
    )
    .is_err());
    assert!(parse(args("run --llama-server y"), cwd, &no_env).is_err());
    assert!(parse(args("run --base-url x --workloads bogus"), cwd, &no_env).is_err());
    assert!(parse(args("run --base-url x --repetitions many"), cwd, &no_env).is_err());
    assert!(parse(args("run --base-url x --api-key-env MISSING"), cwd, &no_env).is_err());
    assert!(parse(args("run --base-url x --bogus 1"), cwd, &no_env).is_err());
    assert!(parse(args("frobnicate"), cwd, &no_env).is_err());
    assert_eq!(parse(Vec::new(), cwd, &no_env).unwrap(), Command::Help);
    let key = |name: &str| (name == "KEY").then(|| "secret".to_string());
    let Command::Run(config) =
        parse(args("run --base-url x --api-key-env KEY"), cwd, &key).unwrap()
    else {
        panic!("expected run");
    };
    assert_eq!(config.api_key.as_deref(), Some("secret"));
}

#[test]
fn cli_parses_ballast() {
    let cwd = Path::new("/tmp");
    assert_eq!(
        parse(args("ballast --gib 1 --seconds 5"), cwd, &no_env).unwrap(),
        Command::Ballast {
            bytes: 1 << 30,
            seconds: Some(5)
        }
    );
    assert_eq!(
        parse(args("ballast --bytes 4096"), cwd, &no_env).unwrap(),
        Command::Ballast {
            bytes: 4096,
            seconds: None
        }
    );
    assert!(parse(args("ballast"), cwd, &no_env).is_err());
    assert!(parse(args("ballast --gib 0"), cwd, &no_env).is_err());
}

#[test]
fn default_out_dir_lands_in_the_repository_output() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".git")).unwrap();
    let nested = dir.path().join("rust").join("lattice-host");
    std::fs::create_dir_all(&nested).unwrap();
    assert_eq!(
        default_out_dir(&nested),
        dir.path().join("output").join("perf")
    );
}

#[test]
fn ballast_is_incompressible_and_touchable() {
    let mut ballast = Ballast::allocate(1 << 20).unwrap();
    assert_eq!(ballast.bytes(), 1 << 20);
    assert!(ballast.distinct_ratio(4096) > 0.99);
    let first = ballast.touch();
    let second = ballast.touch();
    assert_ne!(first, second);
    assert_eq!(Ballast::allocate(0).unwrap().bytes(), 0);
}

#[test]
fn version_parser_reads_llama_cpp_output() {
    assert_eq!(
        parse_version("version: 9270 (7ea23ddf7)\nbuilt with clang").as_deref(),
        Some("9270 (7ea23ddf7)")
    );
    assert_eq!(parse_version("nothing here"), None);
}

#[test]
fn filler_is_deterministic_and_sized() {
    let text = filler_text(300);
    assert_eq!(text, filler_text(300));
    assert_eq!(text.split_whitespace().count(), 300);
    assert_eq!(CHAT_TURNS.len(), 10);
}

fn info(args: &[&str], digest: Option<&str>) -> (EngineInfo, ModelInfo) {
    (
        EngineInfo {
            kind: "llama-server".into(),
            base_url: "http://x".into(),
            build: None,
            binary_sha256: None,
            startup_log: None,
            args: args.iter().map(|a| a.to_string()).collect(),
            spawned: true,
        },
        ModelInfo {
            id: "m".into(),
            file: None,
            digest: digest.map(str::to_string),
            bytes: None,
            draft_digest: None,
        },
    )
}

#[test]
fn plan_hash_tracks_args_and_model() {
    let (engine, model) = info(&["-c", "4096"], Some("sha256:aa"));
    let base = plan_hash(&engine, &model);
    assert_eq!(base, plan_hash(&engine, &model));
    let (other_engine, _) = info(&["-c", "8192"], None);
    assert_ne!(base, plan_hash(&other_engine, &model));
    let (_, other_model) = info(&[], Some("sha256:bb"));
    assert_ne!(base, plan_hash(&engine, &other_model));
    let (joined, _) = info(&["-c4096"], None);
    assert_ne!(base, plan_hash(&joined, &model));
    let mut pinned = engine.clone();
    pinned.binary_sha256 = Some("ab".repeat(32));
    assert_ne!(base, plan_hash(&pinned, &model));
    pinned.startup_log = Some("llama-server-1-2.log".into());
    assert_eq!(
        plan_hash(&pinned, &model),
        plan_hash(
            &EngineInfo {
                startup_log: None,
                ..pinned.clone()
            },
            &model
        )
    );
}

#[test]
fn startup_diagnostics_accept_only_full_verbosity() {
    assert!(super::engine::validate_tuning_args(&args("--verbosity 4")).is_ok());
    assert!(super::engine::validate_tuning_args(&args("--verbosity 2")).is_err());
    assert!(super::engine::validate_tuning_args(&args("--verbosity")).is_err());
}

#[test]
fn llama_server_spec_puts_the_model_first() {
    let spec = LlamaServerSpec {
        binary: "llama-server".into(),
        model: "/m.gguf".into(),
        ctx: 2048,
        extra: vec![],
        draft: None,
        log: "/tmp/x.log".into(),
        ready_timeout: Duration::from_secs(1),
    };
    assert_eq!(&spec.args(1)[..2], ["-m", "/m.gguf"]);
}

async fn mock_engine() -> (String, Arc<AtomicU64>) {
    let calls = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&calls);
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |body: axum::Json<Value>| {
            let counter = Arc::clone(&counter);
            async move {
                let call = counter.fetch_add(1, Ordering::SeqCst);
                let messages = body.0["messages"].as_array().map(Vec::len).unwrap_or(0) as u64;
                let prompt = messages * 20;
                let cached = if call == 0 { 0 } else { prompt.saturating_sub(20) };
                let chunks = [
                    json!({"choices": [{"delta": {"content": "fine"}}], "system_fingerprint": "mock-1"}),
                    json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
                    json!({"choices": [], "usage": {"prompt_tokens": prompt, "completion_tokens": 3, "prompt_tokens_details": {"cached_tokens": cached}}, "timings": {"cache_n": cached, "prompt_n": prompt - cached, "prompt_ms": 5.0, "predicted_n": 3, "predicted_ms": 6.0}}),
                ];
                let mut text = String::new();
                for chunk in chunks {
                    text.push_str(&format!("data: {chunk}\n\n"));
                }
                text.push_str("data: [DONE]\n\n");
                ([("content-type", "text/event-stream")], text)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}"), calls)
}

#[tokio::test]
async fn run_writes_a_complete_report() {
    let (base_url, calls) = mock_engine().await;
    let out = tempfile::tempdir().unwrap();
    let config = RunConfig {
        engine: EngineChoice::Url {
            base_url,
            kind: "mock".into(),
        },
        model_id: "mock/model".into(),
        model_file: None,
        expected_sha256: None,
        draft_sha256: None,
        workloads: vec![
            WorkloadKind::MultiTurnChat,
            WorkloadKind::Prefill { tokens: 64 },
        ],
        repetitions: 2,
        options: SampleOptions {
            temperature: 0.0,
            seed: 7,
            max_tokens: 8,
            thinking: None,
            prompt_cache: true,
        },
        ballast_bytes: 0,
        out_dir: out.path().to_path_buf(),
        api_key: None,
        request_timeout: Duration::from_secs(10),
        measure_bandwidth: false,
        notes: vec!["unit".into()],
        session_nonce: None,
    };
    let (report, path) = run(&config).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2 * 10 + 2 * 2);
    assert_eq!(report.schema, SCHEMA);
    assert_eq!(report.engine.build.as_deref(), Some("mock-1"));
    assert_eq!(report.workloads.len(), 2);
    let chat = &report.workloads[0];
    assert_eq!(chat.name, "w1-multi-turn-chat");
    assert!(chat
        .runs
        .iter()
        .all(|run| run.steps.len() == 10 && run.error.is_none()));
    assert!(chat.summary.warm_reuse_ratio.unwrap().median > 0.5);
    assert_eq!(report.workloads[1].runs[0].steps.len(), 2);
    assert!(report.memory.available_before.is_some());
    assert_eq!(path, report_path(out.path(), &report));
    let saved: PerfReport = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved, report);
    assert!(path.to_string_lossy().contains("mock-mock_model-"));
}

#[tokio::test]
async fn run_records_a_failed_step_without_aborting() {
    let out = tempfile::tempdir().unwrap();
    let config = RunConfig {
        engine: EngineChoice::Url {
            base_url: "http://127.0.0.1:1".into(),
            kind: "dead".into(),
        },
        model_id: "m".into(),
        model_file: None,
        expected_sha256: None,
        draft_sha256: None,
        workloads: vec![WorkloadKind::MultiTurnChat],
        repetitions: 1,
        options: SampleOptions {
            temperature: 0.0,
            seed: 1,
            max_tokens: 4,
            thinking: None,
            prompt_cache: true,
        },
        ballast_bytes: 0,
        out_dir: out.path().to_path_buf(),
        api_key: None,
        request_timeout: Duration::from_secs(2),
        measure_bandwidth: false,
        notes: vec![],
        session_nonce: None,
    };
    let (report, _) = run(&config).await.unwrap();
    let run = &report.workloads[0].runs[0];
    assert!(run.steps.is_empty());
    assert!(run.error.as_deref().unwrap_or("").contains("POST"));
}

#[test]
fn malformed_streams_and_unreported_cache_cannot_score() {
    let mut state = StreamState::default();
    state.feed(&chunk("partial"), 5.0);
    assert!(state.finish(0, 9.0).is_err());
    let mut state = StreamState::default();
    state.feed(&chunk("answer"), 5.0);
    state.feed(&json!({"choices":[{"finish_reason":"stop"}],"usage":{"prompt_tokens":20,"completion_tokens":1}}), 6.0);
    let sample = state.finish(0, 7.0).unwrap().sample;
    assert_eq!(sample.reuse_ratio(), None);
    assert_eq!(sample.decode_tps(), None);
}

#[test]
fn stable_plan_identity_ignores_ephemeral_transport_details() {
    let (first, model) = info(
        &["-m", "/one/model", "--port", "8123", "-c", "4096"],
        Some("sha256:aa"),
    );
    let (mut other, _) = info(
        &["-m", "/two/model", "--port", "9123", "-c", "4096"],
        Some("sha256:aa"),
    );
    assert_eq!(plan_hash(&first, &model), plan_hash(&other, &model));
    other.build = Some("another build".into());
    assert_ne!(plan_hash(&first, &model), plan_hash(&other, &model));
}

#[test]
fn directory_digest_covers_names_and_contents() {
    use sha2::{Digest, Sha256};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a");
    std::fs::write(&path, b"xyz").unwrap();
    let mut expected = Sha256::new();
    expected.update(1u64.to_le_bytes());
    expected.update(b"a");
    expected.update(Sha256::digest(b"xyz"));
    let digest = lattice_backends::assets::hex(&expected.finalize());
    assert_eq!(
        super::artifact::verified_size(dir.path(), &digest).unwrap(),
        3
    );
    std::fs::write(&path, b"xyx").unwrap();
    assert!(super::artifact::verified_size(dir.path(), &digest).is_err());
    std::fs::write(&path, b"xyz").unwrap();
    std::fs::rename(&path, dir.path().join("b")).unwrap();
    assert!(super::artifact::verified_size(dir.path(), &digest).is_err());
}

#[test]
fn benchmark_tuning_flags_preserve_private_listener_and_verified_weights() {
    for argv in [
        "--host 0.0.0.0",
        "-m other.gguf",
        "--api-key secret",
        "--parallel --port",
        "-fa yes",
    ] {
        assert!(super::engine::validate_tuning_args(&args(argv)).is_err());
    }
    assert!(super::engine::validate_tuning_args(&args(
        "--parallel 1 --n-cpu-moe 32 -fa on -ctk q8_0 --cache-ram 0 --ctx-checkpoints 64 --checkpoint-every-n-tokens 128"
    ))
    .is_ok());
    assert!(super::engine::validate_tuning_args(&args("--cache-ram -1")).is_err());
    for url in [
        "http://example.com",
        "http://user:key@localhost",
        "http://localhost/?token=x",
    ] {
        assert!(super::client::ChatClient::new(url, "test", None, Duration::from_secs(2)).is_err());
    }
}

#[test]
fn partial_runs_do_not_bias_report_aggregates() {
    let runs = [RunResult {
        slot: None,
        repetition: 0,
        cold: false,
        steps: vec![sample(1, 25.0, 85)],
        error: Some("disconnected".into()),
    }];
    let summary = WorkloadSummary::from_runs(&runs);
    assert_eq!(summary, WorkloadSummary::default());
}

#[test]
fn needle_scoring_checks_the_observed_length_key_and_finish_reason() {
    use super::quality::{needle, Expected};

    let case = needle(16_384, 1, 42);
    let Expected::Needle { key, .. } = &case.expected else {
        panic!("needle case")
    };
    assert_eq!(case.id, "needle-16384-50pct");
    assert_eq!(
        case.messages[0]["content"]
            .as_str()
            .unwrap()
            .matches(key)
            .count(),
        1
    );
    assert_ne!(case.messages, needle(16_384, 2, 42).messages);
    assert_eq!(case.messages, needle(16_384, 1, 42).messages);
    let mut turn = super::client::ChatTurn {
        sample: sample(0, 1.0, 0),
        text: key.clone(),
        engine_build: None,
    };
    turn.sample.finish = Some("stop".into());
    assert!(!case.score(&turn).passed);
    turn.sample.prompt_tokens = 16_381;
    assert!(case.score(&turn).passed);
    turn.sample.finish = Some("length".into());
    assert!(!case.score(&turn).passed);
    turn.sample.finish = Some("stop".into());
    turn.text = "wrong".into();
    assert!(!case.score(&turn).passed);
}

#[test]
fn rag_scores_separate_coverage_citations_and_answer_text() {
    use super::quality::{Case, Expected};

    let case = Case {
        id: "port".into(),
        messages: Vec::new(),
        expected: Expected::Grounded {
            claims: vec!["4825".into()],
            supporting: vec!["port-record".into()],
            retrieved: vec!["port-record".into(), "other-record".into()],
            abstain: false,
        },
    };
    let mut turn = super::client::ChatTurn {
        sample: sample(0, 2.0, 0),
        text: r#"{"answer":"port 14825","sources":["port-record"]}"#.into(),
        engine_build: None,
    };
    turn.sample.finish = Some("stop".into());
    assert!(!case.score(&turn).answer_correct);
    turn.text = r#"{"answer":"4825","sources":["other-record"]}"#.into();
    let wrong_source = case.score(&turn);
    assert!(wrong_source.answer_correct);
    assert_eq!(wrong_source.citations_correct, Some(false));
    assert!(!wrong_source.passed);
    turn.text = r#"{"answer":"4825","sources":["port-record"]}"#.into();
    let scored = case.score(&turn);
    assert!(scored.passed);
    let digest = scored.prompt_sha256.expect("prompt digest");
    assert_eq!(digest.len(), 64);
    let asked = Case {
        messages: vec![json!({"role": "user", "content": "port?"})],
        ..case
    };
    assert_ne!(asked.score(&turn).prompt_sha256, Some(digest));
    let cases = super::quality::rag_cases().expect("retrieve from fixture");
    assert_eq!(cases.len(), 9);
}
