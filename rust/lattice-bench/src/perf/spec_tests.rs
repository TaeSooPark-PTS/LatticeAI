use std::path::Path;

use serde_json::{json, Value};

use super::cli::{parse, Command};
use super::client::{output_digest, ChatClient, SampleOptions, StreamState};
use super::edit_cases::{requests, CASES};
use super::schema::{RunResult, WorkloadSummary};
use super::workloads::WorkloadKind;

fn no_env(_: &str) -> Option<String> {
    None
}

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_string).collect()
}

fn finished(reasoning: &str, content: &str, timings: &Value) -> super::schema::StepSample {
    let mut state = StreamState::default();
    if !reasoning.is_empty() {
        state.feed(
            &json!({"choices": [{"delta": {"reasoning_content": reasoning}}]}),
            10.0,
        );
    }
    state.feed(&json!({"choices": [{"delta": {"content": content}}]}), 20.0);
    state.feed(
        &json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}),
        30.0,
    );
    state.feed(&json!({"choices": [], "timings": timings}), 31.0);
    state.finish(0, 40.0).unwrap().sample
}

#[test]
fn engine_draft_counters_become_an_acceptance_ratio() {
    let sample = finished(
        "plan",
        "done",
        &json!({"prompt_n": 5, "prompt_ms": 1.0, "predicted_n": 40, "predicted_ms": 20.0, "draft_n": 32, "draft_n_accepted": 24}),
    );
    assert_eq!(sample.draft_tokens, Some(32));
    assert_eq!(sample.draft_accepted, Some(24));
    assert_eq!(sample.draft_acceptance(), Some(0.75));
    let plain = finished(
        "",
        "done",
        &json!({"prompt_n": 5, "prompt_ms": 1.0, "predicted_n": 40, "predicted_ms": 20.0}),
    );
    assert_eq!((plain.draft_tokens, plain.draft_acceptance()), (None, None));
}

#[test]
fn acceptance_rejects_impossible_counters() {
    let mut sample = finished("", "x", &json!({"predicted_n": 2, "predicted_ms": 1.0}));
    sample.draft_tokens = Some(0);
    sample.draft_accepted = Some(0);
    assert_eq!(sample.draft_acceptance(), None);
    sample.draft_tokens = Some(4);
    sample.draft_accepted = Some(5);
    assert_eq!(sample.draft_acceptance(), None);
}

#[test]
fn output_digest_covers_reasoning_and_answer_separately() {
    let sample = finished("ab", "cd", &json!({"predicted_n": 2, "predicted_ms": 1.0}));
    assert_eq!(
        sample.output_sha256.as_deref(),
        Some(output_digest("ab", "cd").as_str())
    );
    assert_ne!(output_digest("ab", "cd"), output_digest("abc", "d"));
    assert_ne!(output_digest("", "abcd"), output_digest("abcd", ""));
    assert_eq!(output_digest("ab", "cd").len(), 64);
}

#[test]
fn summary_reports_median_draft_acceptance_over_successful_runs() {
    let accepted = |drafted: u64, accepted: u64| {
        let mut sample = finished("", "x", &json!({"predicted_n": 2, "predicted_ms": 1.0}));
        sample.draft_tokens = Some(drafted);
        sample.draft_accepted = Some(accepted);
        sample
    };
    let runs = vec![
        RunResult {
            slot: None,
            repetition: 0,
            cold: true,
            steps: vec![accepted(10, 5), accepted(10, 9)],
            error: None,
        },
        RunResult {
            slot: None,
            repetition: 1,
            cold: false,
            steps: vec![accepted(10, 1)],
            error: Some("failed".into()),
        },
    ];
    let summary = WorkloadSummary::from_runs(&runs);
    let stat = summary.draft_acceptance.unwrap();
    assert_eq!((stat.n, stat.median), (2, 0.7));
    let encoded = serde_json::to_value(WorkloadSummary::default()).unwrap();
    assert!(encoded.get("draft_acceptance").is_none());
}

#[test]
fn code_edit_workload_echoes_three_languages() {
    let kind = WorkloadKind::parse("spec-code", 0).unwrap();
    assert_eq!(kind, WorkloadKind::CodeEdit);
    assert_eq!(WorkloadKind::parse("code-edit", 0).unwrap(), kind);
    assert_eq!(kind.name(), "spec-code");
    let built = requests("system text");
    assert_eq!(built.len(), CASES.len());
    for (request, (language, source, change)) in built.iter().zip(CASES) {
        assert_eq!(request.len(), 2);
        assert_eq!(request[0]["content"], "system text");
        let user = request[1]["content"].as_str().unwrap();
        assert!(user.contains(&format!("```{language}\n")));
        assert!(user.contains(source));
        assert!(user.contains(change));
        assert!(source.lines().count() >= 40);
    }
}

#[test]
fn thinking_switch_reaches_the_chat_template_only_when_set() {
    let client = ChatClient::new(
        "http://127.0.0.1:9",
        "m",
        None,
        std::time::Duration::from_secs(1),
    )
    .unwrap();
    let mut options = SampleOptions {
        temperature: 0.0,
        seed: 1,
        max_tokens: 8,
        thinking: None,
        prompt_cache: true,
    };
    assert!(client
        .body(&[], options)
        .get("chat_template_kwargs")
        .is_none());
    options.thinking = Some(false);
    assert_eq!(
        client.body(&[], options)["chat_template_kwargs"],
        json!({"enable_thinking": false})
    );
    let cwd = Path::new("/tmp/nowhere");
    let Command::Run(config) = parse(
        args("run --base-url http://127.0.0.1:9 --model-id m --workloads spec-code --thinking off"),
        cwd,
        &no_env,
    )
    .unwrap() else {
        panic!("expected run");
    };
    assert_eq!(config.options.thinking, Some(false));
    assert_eq!(config.workloads, vec![WorkloadKind::CodeEdit]);
    assert!(parse(
        args("run --base-url http://127.0.0.1:9 --model-id m --thinking maybe"),
        cwd,
        &no_env,
    )
    .is_err());
}

#[test]
fn report_schema_declares_the_speculative_fields() {
    let schema: Value =
        serde_json::from_str(include_str!("../../examples/perf-report.schema.json")).unwrap();
    let step = &schema["$defs"]["step"]["properties"];
    for key in ["draft_tokens", "draft_accepted", "output_sha256"] {
        assert!(step.get(key).is_some(), "{key}");
    }
    assert!(schema["$defs"]["summary"]["properties"]
        .get("draft_acceptance")
        .is_some());
    assert!(schema["properties"]["conditions"]["properties"]
        .get("thinking")
        .is_some());
}

#[test]
fn speculative_tuning_flags_are_validated() {
    use super::engine::validate_tuning_args;
    assert!(validate_tuning_args(&args(
        "--spec-type ngram-mod,ngram-simple --spec-draft-n-max 16 --spec-draft-n-min 0 --spec-ngram-mod-n-match 24"
    ))
    .is_ok());
    for argv in [
        "--spec-type",
        "--spec-type turbo",
        "--spec-type ngram-mod,turbo",
        "--spec-draft-n-max -3",
        "--spec-draft-model /tmp/unverified.gguf",
    ] {
        assert!(validate_tuning_args(&args(argv)).is_err(), "{argv}");
    }
}

#[test]
fn a_draft_model_needs_a_digest_and_a_managed_engine() {
    let cwd = Path::new("/tmp/nowhere");
    let digest = "b".repeat(64);
    let base = format!(
        "run --llama-server /bin/llama-server --model-file /m/t.gguf --model-sha256 {} --workloads spec-code",
        "a".repeat(64)
    );
    let Command::Run(config) = parse(
        args(&format!(
            "{base} --draft-model /m/d.gguf --draft-sha256 {digest}"
        )),
        cwd,
        &no_env,
    )
    .unwrap() else {
        panic!("expected run");
    };
    let super::runner::EngineChoice::LlamaServer(spec) = &config.engine else {
        panic!("expected llama-server");
    };
    assert_eq!(config.draft_sha256.as_deref(), Some(digest.as_str()));
    let argv = spec.args(7);
    assert!(argv
        .windows(2)
        .any(|pair| pair == ["--spec-draft-model", "/m/d.gguf"]));
    for bad in [
        format!("{base} --draft-model /m/d.gguf"),
        format!("{base} --draft-sha256 {digest}"),
        format!("{base} --draft-model /m/d.gguf --draft-sha256 xyz"),
        format!(
            "run --base-url http://127.0.0.1:9 --model-id m --draft-model /m/d.gguf --draft-sha256 {digest}"
        ),
    ] {
        assert!(parse(args(&bad), cwd, &no_env).is_err(), "{bad}");
    }
}

#[test]
fn the_draft_digest_is_part_of_the_plan_identity() {
    use super::runner::plan_hash;
    use super::schema::{EngineInfo, ModelInfo};
    let engine = EngineInfo {
        kind: "llama-server".into(),
        base_url: "http://x".into(),
        build: None,
        binary_sha256: None,
        startup_log: None,
        args: vec!["--spec-draft-model".into(), "/m/d.gguf".into()],
        spawned: true,
    };
    let mut model = ModelInfo {
        id: "m".into(),
        file: None,
        digest: Some("sha256:aa".into()),
        bytes: None,
        draft_digest: Some(format!("sha256:{}", "1".repeat(64))),
    };
    let first = plan_hash(&engine, &model);
    model.draft_digest = Some(format!("sha256:{}", "2".repeat(64)));
    assert_ne!(first, plan_hash(&engine, &model));
}

#[test]
fn a_fixed_session_nonce_makes_prompts_comparable_across_reports() {
    use super::client::prompt_digest;
    let cwd = Path::new("/tmp/nowhere");
    let Command::Run(config) = parse(
        args("run --base-url http://127.0.0.1:9 --model-id m --session-nonce d7-a1"),
        cwd,
        &no_env,
    )
    .unwrap() else {
        panic!("expected run");
    };
    assert_eq!(config.session_nonce.as_deref(), Some("d7-a1"));
    for bad in ["bad nonce", "a/b", &"x".repeat(33)] {
        let mut argv = args("run --base-url http://127.0.0.1:9 --model-id m --session-nonce");
        argv.push(bad.to_string());
        assert!(parse(argv, cwd, &no_env).is_err(), "{bad}");
    }
    let first = [json!({"role": "user", "content": "a"})];
    let second = [json!({"role": "user", "content": "b"})];
    assert_eq!(prompt_digest(&first), prompt_digest(&first));
    assert_ne!(prompt_digest(&first), prompt_digest(&second));
    assert_eq!(prompt_digest(&first).len(), 64);
}
