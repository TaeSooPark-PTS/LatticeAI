use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::Digest;

use super::*;

const HELP_9270: &str = include_str!("../../../tests/fixtures/llama_server/help-9270.txt");
const HELP_LEGACY: &str = include_str!("../../../tests/fixtures/llama_server/help-legacy.txt");
const SNAPSHOTS: &str = include_str!("../../../tests/fixtures/llama_server/args_snapshots.json");

#[derive(Deserialize)]
struct Snapshot {
    name: String,
    help: String,
    plan: LlamaServerPlan,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    dropped: Vec<DroppedOption>,
    #[serde(default)]
    error: Option<String>,
}

fn features(name: &str) -> ServerFeatures {
    ServerFeatures::from_help(if name == "legacy" {
        HELP_LEGACY
    } else {
        HELP_9270
    })
}

#[test]
fn compiled_arguments_match_every_plan_snapshot() {
    let snapshots: Vec<Snapshot> = serde_json::from_str(SNAPSHOTS).expect("snapshots");
    assert!(snapshots.len() >= 7);
    for snapshot in snapshots {
        let outcome = compile(&snapshot.plan, &features(&snapshot.help));
        match snapshot.error {
            Some(expected) => {
                let error = outcome.expect_err(&snapshot.name);
                assert_eq!(error.to_string(), expected, "{}", snapshot.name);
            }
            None => {
                let compiled = outcome.unwrap_or_else(|error| panic!("{}: {error}", snapshot.name));
                assert_eq!(compiled.args, snapshot.args, "{}", snapshot.name);
                assert_eq!(compiled.dropped, snapshot.dropped, "{}", snapshot.name);
            }
        }
    }
}

#[test]
fn help_parsing_reads_aliases_and_skips_removed_options() {
    let pinned = features("9270");
    for flag in [
        "--model",
        "-m",
        "--api-key",
        "--ctx-size",
        "-c",
        "--n-cpu-moe",
        "-ncmoe",
        "--spec-draft-model",
        "-md",
        "--spec-type",
        "--offline",
        "--no-ui",
        "--no-webui",
        "-no-kvu",
        "--usage",
    ] {
        assert!(pinned.supports(flag), "{flag}");
    }
    for flag in [
        "--draft-max",
        "--draft",
        "--draft-min",
        "--spec-ngram-size-n",
        "-----",
    ] {
        assert!(!pinned.supports(flag), "{flag}");
    }
    assert!(pinned.deprecated("--no-webui"));
    assert!(!pinned.deprecated("--no-ui"));
    assert_eq!(
        pinned.preferred(&["--no-webui", "--no-ui"]),
        Some("--no-ui")
    );
    assert_eq!(pinned.signature("--flash-attn"), Some("[on|off|auto]"));
    let legacy = features("legacy");
    assert!(legacy.supports("--draft-max"));
    assert_eq!(legacy.signature("-fa"), Some("enable"));
    assert!(ServerFeatures::from_help("").is_empty());
}

#[test]
fn the_plan_requires_an_api_key_and_concrete_bounds() {
    let plan: LlamaServerPlan = serde_json::from_value(serde_json::json!({
        "model_file": "/m.gguf", "alias": "m", "port": 1, "ctx_tokens": 1,
        "gpu_layers": {"mode": "auto"}, "flash_attention": "on",
        "cache_type_k": null, "cache_type_v": null
    }))
    .expect("plan");
    let no_key =
        ServerFeatures::from_options(["--model", "--alias", "--host", "--port", "--ctx-size"]);
    assert_eq!(
        compile(&plan, &no_key),
        Err(ArgsError::Unsupported { option: "api_key" })
    );
    let pinned = features("9270");
    for broken in [
        LlamaServerPlan {
            alias: " ".into(),
            ..plan.clone()
        },
        LlamaServerPlan {
            port: 0,
            ..plan.clone()
        },
        LlamaServerPlan {
            ctx_tokens: 0,
            ..plan.clone()
        },
        LlamaServerPlan {
            speculative: Some(Speculative::Draft {
                model: PathBuf::from("/d.gguf"),
                max_tokens: 2,
                min_tokens: 3,
            }),
            ..plan.clone()
        },
    ] {
        assert!(matches!(
            compile(&broken, &pinned),
            Err(ArgsError::InvalidPlan { .. })
        ));
    }
    let minimal = ServerFeatures::from_options([
        "--model",
        "--alias",
        "--host",
        "--port",
        "--ctx-size",
        "--api-key",
    ]);
    let compiled = compile(&plan, &minimal).expect("minimal");
    assert_eq!(compiled.args.len(), 10);
    let reasons: Vec<&str> = compiled
        .dropped
        .iter()
        .map(|item| item.option.as_str())
        .collect();
    assert_eq!(
        reasons,
        ["gpu_layers", "flash_attention", "jinja", "offline", "no_ui"]
    );
}

#[test]
fn environment_plans_keep_the_previous_defaults_and_overrides() {
    let none = |_: &str| None;
    let plan =
        LlamaServerPlan::from_environment(PathBuf::from("/m.gguf"), "m", None, 64.0, 9, &none);
    assert_eq!(plan.ctx_tokens, 32_768);
    assert_eq!(plan.gpu_layers, GpuLayers::Auto);
    assert_eq!(plan.flash_attention, FlashAttention::On);
    assert_eq!(plan.cache_type_k, Some(KvCacheType::Q8_0));
    assert_eq!(plan.cache_type_v, Some(KvCacheType::Q8_0));
    assert_eq!(plan.speculative, None);
    let env = |key: &str| match key {
        "LATTICEAI_LLAMACPP_CTX_SIZE" => Some("4096".to_string()),
        "LATTICEAI_LLAMACPP_GPU_LAYERS" => Some("20".to_string()),
        "LATTICEAI_LLAMACPP_N_CPU_MOE" => Some("6".to_string()),
        "LATTICEAI_LLAMACPP_DRAFT_MODEL" => Some("/d.gguf".to_string()),
        _ => None,
    };
    let plan = LlamaServerPlan::from_environment(
        PathBuf::from("/m.gguf"),
        "m",
        Some(PathBuf::from("/p.gguf")),
        8.0,
        9,
        &env,
    );
    assert_eq!(plan.ctx_tokens, 4096);
    assert_eq!(plan.gpu_layers, GpuLayers::Count(20));
    assert_eq!(plan.n_cpu_moe, Some(6));
    assert_eq!(plan.mmproj, Some(PathBuf::from("/p.gguf")));
    assert!(matches!(
        plan.speculative,
        Some(Speculative::Draft { max_tokens: 4, .. })
    ));
    assert_eq!(GpuLayers::parse("ALL"), Some(GpuLayers::All));
    assert_eq!(GpuLayers::parse("lots"), None);
}

#[test]
fn the_speculative_switch_overrides_the_plan_and_off_wins_over_a_draft() {
    use crate::runtime::llama_server::args::resolve_speculative;
    let planned = Some(Speculative::NgramSimple);
    let none = |_: &str| None;
    assert_eq!(resolve_speculative(planned.clone(), &none), planned);
    let with = |value: &'static str, draft: bool| {
        move |key: &str| match key {
            "LATTICEAI_LLAMACPP_SPECULATIVE" => Some(value.to_string()),
            "LATTICEAI_LLAMACPP_DRAFT_MODEL" if draft => Some("/d.gguf".to_string()),
            _ => None,
        }
    };
    assert_eq!(
        resolve_speculative(planned.clone(), &with("OFF", true)),
        None
    );
    assert_eq!(
        resolve_speculative(planned.clone(), &with("none", false)),
        None
    );
    assert_eq!(
        resolve_speculative(None, &with("ngram-mod", false)),
        Some(Speculative::NgramMod)
    );
    assert_eq!(
        resolve_speculative(None, &with("mtp", false)),
        Some(Speculative::Mtp)
    );
    assert_eq!(
        resolve_speculative(planned.clone(), &with("turbo", false)),
        planned
    );
    assert!(matches!(
        resolve_speculative(planned, &with("ngram-mod", true)),
        Some(Speculative::Draft { min_tokens: 0, .. })
    ));
}

fn write_build(root: &Path, target: &str, revision: &str, body: &[u8]) -> PathBuf {
    let digest: String = sha2::Sha256::digest(body)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let dir = root.join(target).join(revision).join(&digest);
    std::fs::create_dir_all(&dir).expect("dir");
    let binary = if target.starts_with("windows") {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    std::fs::write(dir.join(binary), body).expect("binary");
    let pinned = pin().expect("pin");
    let manifest = serde_json::json!({
        "schema": pinned.manifest_schema,
        "repository": pinned.repository,
        "revision": revision,
        "target": target,
        "binary": binary,
        "bytes": body.len(),
        "sha256": digest,
        "version": format!("{} ({})", pinned.build, pinned.short_revision()),
        "options": ["--model", "--api-key"],
        "cmake_flags": ["-DGGML_METAL=ON"],
    });
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).expect("manifest");
    dir
}

#[test]
fn pinned_builds_are_located_and_verified_against_their_manifest() {
    let root = tempfile::tempdir().expect("root");
    let pinned = pin().expect("pin");
    assert_eq!(pinned.revision.len(), 40);
    assert!(pinned.matches_version("1.1.1 (build 12977, commit 1579b0254)"));
    assert!(!pinned.matches_version("9100 (0123456789)"));
    assert!(locate(root.path(), "macos-arm64", &pinned).is_none());
    let dir = write_build(
        root.path(),
        "macos-arm64",
        &pinned.revision,
        b"engine-bytes",
    );
    write_build(
        root.path(),
        "macos-arm64",
        "0000000000000000000000000000000000000000",
        b"other",
    );
    let candidate = locate(root.path(), "macos-arm64", &pinned).expect("candidate");
    assert_eq!(candidate.dir, dir);
    let verified = verify(&candidate, &pinned, "macos-arm64").expect("verified");
    assert_eq!(verified.manifest.options, ["--model", "--api-key"]);
    assert!(matches!(
        verify(&candidate, &pinned, "linux-x64"),
        Err(PinError::Mismatch { .. })
    ));
    std::fs::write(&candidate.binary, b"engine-bytez").expect("tamper");
    let error = verify(&candidate, &pinned, "macos-arm64").expect_err("tampered");
    assert!(error.to_string().contains("sha256"), "{error}");
    std::fs::write(&candidate.binary, b"short").expect("resize");
    let error = verify(&candidate, &pinned, "macos-arm64").expect_err("resized");
    assert!(error.to_string().contains("bytes"), "{error}");
    std::fs::write(candidate.dir.join("manifest.json"), "{").expect("corrupt");
    assert!(matches!(
        verify(&candidate, &pinned, "macos-arm64"),
        Err(PinError::Manifest { .. })
    ));
}

#[test]
fn engine_roots_follow_the_override_then_the_data_directory() {
    let home = Path::new("/home/u");
    let none = |_: &str| None;
    assert_eq!(
        engine_root(home, &none),
        PathBuf::from("/home/u/.ltcai/engines/llama-server")
    );
    let data = |key: &str| (key == "LATTICEAI_DATA_DIR").then(|| "/data".to_string());
    assert_eq!(
        engine_root(home, &data),
        PathBuf::from("/data/engines/llama-server")
    );
    let explicit = |key: &str| (key == "LATTICEAI_ENGINE_DIR").then(|| "/opt/engines".to_string());
    assert_eq!(
        engine_root(home, &explicit),
        PathBuf::from("/opt/engines/llama-server")
    );
    assert_eq!(target_name("macos", "aarch64"), Some("macos-arm64"));
    assert_eq!(target_name("windows", "x86_64"), Some("windows-x64"));
    assert_eq!(target_name("linux", "x86_64"), Some("linux-x64"));
    assert_eq!(target_name("macos", "x86_64"), None);
}

#[tokio::test]
async fn engine_logs_rotate_cap_and_keep_a_tail() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("engines").join("llama-server.log");
    let first = EngineLog::create(&path, 16).await.expect("first");
    first
        .drain(std::io::Cursor::new(b"0123456789abcdefXYZ".to_vec()))
        .await
        .expect("drain");
    assert_eq!(first.written().await, (16, true));
    assert!(first.tail().await.ends_with("XYZ"));
    let body = std::fs::read_to_string(&path).expect("log");
    assert!(body.starts_with("0123456789abcdef"));
    assert!(body.contains("size cap"));
    let second = EngineLog::create(&path, LOG_CAP_BYTES)
        .await
        .expect("second");
    assert_eq!(second.path(), path.as_path());
    assert!(path.with_extension("log.1").is_file());
    assert_eq!(std::fs::read_to_string(&path).expect("fresh"), "");
}

#[test]
fn lazy_engram_cpu_and_lora_compile_flags_and_env_overrides() {
    use crate::runtime::llama_server::args::{resolve_lazy_engram, resolve_lora};
    let none = |_: &str| None;
    assert!(resolve_lazy_engram(
        Path::new("/models/Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"),
        "unsloth/Qwen4-35B-A3B-GGUF",
        &none
    ));
    assert!(!resolve_lazy_engram(
        Path::new("/models/Qwen3.6-35B-A3B-Q4_K_M.gguf"),
        "ggml-org/Qwen3.6-35B-A3B-GGUF",
        &none
    ));
    let off_engram =
        |key: &str| (key == "LATTICEAI_LLAMACPP_LAZY_ENGRAM").then(|| "off".to_string());
    assert!(!resolve_lazy_engram(
        Path::new("/models/Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"),
        "unsloth/Qwen4-35B-A3B-GGUF",
        &off_engram
    ));
    let detected = Some(PathBuf::from("/models/qwen4-35b-a3b-multilingual-fix.gguf"));
    assert_eq!(resolve_lora(detected.clone(), &none), detected);
    let off_lora = |key: &str| (key == "LATTICEAI_LLAMACPP_LORA").then(|| "off".to_string());
    assert_eq!(resolve_lora(detected.clone(), &off_lora), None);
    let custom_lora =
        |key: &str| (key == "LATTICEAI_LLAMACPP_LORA").then(|| "/custom/fix.gguf".to_string());
    assert_eq!(
        resolve_lora(detected.clone(), &custom_lora),
        Some(PathBuf::from("/custom/fix.gguf"))
    );

    let mut plan = LlamaServerPlan::from_environment(
        PathBuf::from("/models/Qwen4-35B-A3B-UD-IQ4_XS-00001-of-00002.gguf"),
        "unsloth/Qwen4-35B-A3B-GGUF",
        Some(PathBuf::from("/models/mmproj-BF16.gguf")),
        32.0,
        8081,
        &none,
    );
    plan.lora = detected;
    assert!(plan.lazy_engram_cpu);

    let features_12977 = ServerFeatures::from_options([
        "--model",
        "--alias",
        "--host",
        "--port",
        "--ctx-size",
        "--api-key",
        "--n-gpu-layers",
        "--flash-attn",
        "--cache-type-k",
        "--cache-type-v",
        "--mmproj",
        "--load-mode",
        "--lazy-mode",
        "--override-tensor",
        "--lora",
        "--jinja",
        "--offline",
        "--no-ui",
    ]);
    let compiled = compile(&plan, &features_12977).expect("compiled");
    let has_pair = |flag: &str, val: &str| {
        compiled
            .args
            .windows(2)
            .any(|pair| pair[0] == flag && pair[1] == val)
    };
    assert!(has_pair("--load-mode", "mmap"), "{:?}", compiled.args);
    assert!(has_pair("--lazy-mode", "on"), "{:?}", compiled.args);
    assert!(
        has_pair("--override-tensor", "per_layer_token_embd=CPU"),
        "{:?}",
        compiled.args
    );
    assert!(
        has_pair("--lora", "/models/qwen4-35b-a3b-multilingual-fix.gguf"),
        "{:?}",
        compiled.args
    );
    assert!(
        has_pair("--mmproj", "/models/mmproj-BF16.gguf"),
        "{:?}",
        compiled.args
    );
}

const HELP_DFLASH2: &str = "\
-m, --model FNAME                       model path
-a, --alias STRING                      served alias
--host HOST                             ip address to listen
--port PORT                             port to listen
-c, --ctx-size N                        size of the prompt context
--api-key KEY                           API key to use for authentication
--spec-type [none|ngram-simple|ngram-mod|draft-mtp|draft-dflash2]
                                        speculative decoding type (default: none)
-md, --model-draft, --spec-draft-model FNAME
                                        draft model for speculative decoding
";

fn dflash_plan() -> LlamaServerPlan {
    let none = |_: &str| None;
    let mut plan = LlamaServerPlan::from_environment(
        PathBuf::from("/m/Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"),
        "meta-models/Muse-Glimmer-1.5-30B-GGUF",
        None,
        32.0,
        8082,
        &none,
    );
    plan.speculative = Some(Speculative::DFlash2 {
        model: PathBuf::from("/m/dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"),
    });
    plan
}

#[test]
fn dflash2_is_detected_from_spec_type_help_and_compiles_with_the_drafter() {
    let features = ServerFeatures::from_help(HELP_DFLASH2);
    assert!(features.mentions("draft-dflash2"));
    assert!(features.mentions(DFLASH2_SPEC_TYPE));
    assert!(!features.mentions("draft-dflash"));
    assert!(!features.mentions(""));
    assert!(super::args::supports_dflash2(&features));
    let compiled = compile(&dflash_plan(), &features).expect("compiled");
    let joined = compiled.args.join(" ");
    assert!(
        joined.contains(
            "--spec-type draft-dflash2 --spec-draft-model /m/dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"
        ),
        "{joined}"
    );
    assert!(
        !compiled
            .dropped
            .iter()
            .any(|dropped| dropped.option.starts_with("speculative")),
        "{:?}",
        compiled.dropped
    );
    let serialized = serde_json::to_value(dflash_plan().speculative).expect("json");
    assert_eq!(serialized["kind"], "dflash2");
}

#[test]
fn dflash2_is_dropped_without_falling_back_to_plain_draft_decoding() {
    for features in [
        features("9270"),
        ServerFeatures::from_options([
            "--model",
            "--alias",
            "--host",
            "--port",
            "--ctx-size",
            "--api-key",
            "--spec-type",
            "--model-draft",
            "--draft-max",
            "--draft-min",
        ]),
    ] {
        assert!(!super::args::supports_dflash2(&features));
        let compiled = compile(&dflash_plan(), &features).expect("compiled");
        assert!(
            !compiled.args.iter().any(|arg| arg.contains("dflash")
                || arg == "--model-draft"
                || arg == "--spec-draft-model"
                || arg == "--draft-max"),
            "{:?}",
            compiled.args
        );
        assert!(compiled
            .dropped
            .iter()
            .any(|dropped| dropped.option == "speculative.dflash2"));
    }
    let pinned = ServerFeatures::from_options(["--spec-type", "--spec-draft-model"])
        .with_description("--spec-type", "ngram-simple|draft-mtp|draft-dflash2")
        .with_description("--unknown", "draft-dflash2");
    assert!(pinned.mentions("draft-dflash2"));
}

#[test]
fn the_speculative_switch_selects_dflash2_only_with_a_drafter() {
    use crate::runtime::llama_server::args::resolve_speculative;
    let planned = Some(Speculative::DFlash2 {
        model: PathBuf::from("/p/dflash-x.gguf"),
    });
    let switch = |value: &'static str, draft: Option<&'static str>| {
        move |key: &str| match key {
            "LATTICEAI_LLAMACPP_SPECULATIVE" => Some(value.to_string()),
            "LATTICEAI_LLAMACPP_DRAFT_MODEL" => draft.map(str::to_string),
            _ => None,
        }
    };
    assert_eq!(
        resolve_speculative(planned.clone(), &switch("dflash2", None)),
        planned
    );
    assert_eq!(
        resolve_speculative(None, &switch("draft-dflash2", Some("/e/dflash-y.gguf"))),
        Some(Speculative::DFlash2 {
            model: PathBuf::from("/e/dflash-y.gguf")
        })
    );
    assert_eq!(
        resolve_speculative(Some(Speculative::Mtp), &switch("dflash2", None)),
        Some(Speculative::Mtp)
    );
    assert_eq!(resolve_speculative(planned, &switch("off", None)), None);
}
