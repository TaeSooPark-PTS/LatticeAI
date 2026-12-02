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
fn llamacpp_context_scales_with_memory() {
    let env = |_: &str| None;
    let args = llamacpp_args(Path::new("/m.gguf"), "m", None, 64.0, &env);
    assert_eq!(
        args[args.iter().position(|arg| arg == "-c").expect("c") + 1],
        "32768"
    );
    let args = llamacpp_args(
        Path::new("/m.gguf"),
        "m",
        Some(Path::new("/p.gguf")),
        8.0,
        &env,
    );
    assert_eq!(
        args[args.iter().position(|arg| arg == "-c").expect("c") + 1],
        "8192"
    );
    assert_eq!(args.last().map(String::as_str), Some("/p.gguf"));
    let env = |key: &str| (key == "LATTICEAI_LLAMACPP_CTX_SIZE").then(|| "4096".to_string());
    let args = llamacpp_args(Path::new("/m.gguf"), "m", None, 64.0, &env);
    assert!(args.contains(&"4096".to_string()));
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
