use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lattice_sys::HardwareProfile;
use serde_json::json;

use super::*;

fn env_map(pairs: Vec<(&'static str, String)>) -> impl Fn(&str) -> Option<String> {
    let map: BTreeMap<&'static str, String> = pairs.into_iter().collect();
    move |key: &str| map.get(key).cloned()
}

fn test_hw(ram_gb: u64) -> HardwareProfile {
    let total = ram_gb * 1024 * 1024 * 1024;
    let mut hw = lattice_sys::detect();
    hw.memory.total = total;
    hw.memory.available = Some(total * 3 / 4);
    hw.memory.gpu_working_set_limit = Some(total * 3 / 4);
    hw.memory.unified = true;
    hw
}

fn write_minimal_gguf(path: &Path, arch: &str) {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"GGUF");
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes());
    let kvs: Vec<(&str, u32, Vec<u8>)> = vec![
        ("general.architecture", 8, {
            let mut v = (arch.len() as u64).to_le_bytes().to_vec();
            v.extend_from_slice(arch.as_bytes());
            v
        }),
        ("llama.block_count", 4, 4u32.to_le_bytes().to_vec()),
        ("llama.context_length", 4, 8192u32.to_le_bytes().to_vec()),
        ("llama.embedding_length", 4, 512u32.to_le_bytes().to_vec()),
        ("llama.attention.head_count", 4, 8u32.to_le_bytes().to_vec()),
        (
            "llama.attention.head_count_kv",
            4,
            4u32.to_le_bytes().to_vec(),
        ),
    ];
    bytes.extend_from_slice(&(kvs.len() as u64).to_le_bytes());
    for (key, vtype, val) in kvs {
        bytes.extend_from_slice(&(key.len() as u64).to_le_bytes());
        bytes.extend_from_slice(key.as_bytes());
        bytes.extend_from_slice(&vtype.to_le_bytes());
        bytes.extend_from_slice(&val);
    }
    fs::write(path, bytes).expect("write gguf");
}

fn write_minimal_lora_gguf(path: &Path) {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"GGUF");
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&0u64.to_le_bytes());
    bytes.extend_from_slice(&2u64.to_le_bytes());
    for (key, value) in [("general.type", "adapter"), ("adapter.type", "lora")] {
        bytes.extend_from_slice(&(key.len() as u64).to_le_bytes());
        bytes.extend_from_slice(key.as_bytes());
        bytes.extend_from_slice(&8u32.to_le_bytes());
        bytes.extend_from_slice(&(value.len() as u64).to_le_bytes());
        bytes.extend_from_slice(value.as_bytes());
    }
    fs::write(path, bytes).expect("write lora");
}

fn write_valid_safetensors(path: &Path) {
    let header = br#"{"w":{"dtype":"F16","shape":[2,2],"data_offsets":[0,8]}}"#;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&(header.len() as u64).to_le_bytes());
    bytes.extend_from_slice(header);
    bytes.extend_from_slice(&[0u8; 8]);
    fs::write(path, bytes).expect("write safetensors");
}

fn create_mlx_dir(dir: &Path) {
    fs::create_dir_all(dir).expect("mkdir");
    fs::write(
        dir.join("config.json"),
        r#"{"model_type":"llama","hidden_size":512,"num_hidden_layers":4,"num_attention_heads":8,"num_key_value_heads":4,"max_position_embeddings":8192,"quantization":{"bits":4,"group_size":64}}"#,
    )
    .expect("config");
    write_valid_safetensors(&dir.join("model.safetensors"));
}

#[test]
fn gguf_discovery_groups_split_shards_and_excludes_auxiliaries() {
    let home = tempfile::tempdir().expect("home");
    let data = home.path().join(".ltcai");
    let model_dir = home.path().join(".lmstudio/models/org/qwen-split");
    fs::create_dir_all(&model_dir).expect("mkdir");

    let shard1 = model_dir.join("Qwen-7B-Q4_K_M-00001-of-00002.gguf");
    let shard2 = model_dir.join("Qwen-7B-Q4_K_M-00002-of-00002.gguf");
    write_minimal_gguf(&shard1, "llama");
    write_minimal_gguf(&shard2, "llama");
    let expected_size = fs::metadata(&shard1).unwrap().len() + fs::metadata(&shard2).unwrap().len();

    let mmproj = model_dir.join("mmproj-Qwen-f16.gguf");
    write_minimal_gguf(&mmproj, "clip");
    let dflash = model_dir.join("dflash-Qwen-7B-Q4_K_M-00001-of-00002.gguf");
    write_minimal_gguf(&dflash, "llama");
    write_minimal_gguf(&model_dir.join("mtp-Qwen.gguf"), "llama");
    write_minimal_gguf(&model_dir.join("eagle3-Qwen.gguf"), "llama");
    let lora = model_dir.join("custom-adapter.gguf");
    write_minimal_lora_gguf(&lora);
    fs::write(model_dir.join("broken-zero.gguf"), b"").expect("zero");
    fs::write(model_dir.join("corrupt.gguf"), b"NOTGGUF").expect("corrupt");
    fs::write(model_dir.join("partial.gguf.part"), b"GGUF").expect("part");

    let incomplete_dir = home.path().join(".lmstudio/models/org/incomplete-split");
    fs::create_dir_all(&incomplete_dir).expect("mkdir");
    write_minimal_gguf(&incomplete_dir.join("Missing-00001-of-00002.gguf"), "llama");

    let env = env_map(vec![]);
    let snapshot = scan_local_models(
        home.path(),
        &data,
        &env,
        &test_hw(32),
        32.0,
        None,
        DiscoveryOptions::default(),
    );

    assert_eq!(snapshot.local_models.len(), 1);
    let found = &snapshot.local_models[0];
    assert_eq!(found.format, LocalModelFormat::Gguf);
    assert_eq!(found.engine, "llamacpp");
    assert_eq!(found.source, LocalModelSource::Lmstudio);
    assert_eq!(found.display_name, "Qwen-7B-Q4_K_M");
    assert_eq!(found.size_bytes, expected_size);
    assert_eq!(
        found.companion_mmproj,
        Some(
            fs::canonicalize(&mmproj)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_eq!(
        found.companion_dflash,
        Some(
            fs::canonicalize(&dflash)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_eq!(
        found.companion_lora,
        Some(
            fs::canonicalize(&lora)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        )
    );
    assert_ne!(found.fit_status, FitStatus::Unknown);
}

#[test]
fn mlx_detection_validates_config_and_safetensors_and_skips_broken_dirs() {
    let home = tempfile::tempdir().expect("home");
    let data = home.path().join(".ltcai");
    let custom = tempfile::tempdir().expect("custom");

    let valid = custom.path().join("valid-mlx");
    create_mlx_dir(&valid);

    let invalid_json = custom.path().join("invalid-json");
    fs::create_dir_all(&invalid_json).unwrap();
    fs::write(invalid_json.join("config.json"), b"{bad").unwrap();
    write_valid_safetensors(&invalid_json.join("model.safetensors"));

    let missing_type = custom.path().join("missing-type");
    fs::create_dir_all(&missing_type).unwrap();
    fs::write(missing_type.join("config.json"), r#"{"hidden_size":512}"#).unwrap();
    write_valid_safetensors(&missing_type.join("model.safetensors"));

    let zero_shard = custom.path().join("zero-shard");
    fs::create_dir_all(&zero_shard).unwrap();
    fs::write(zero_shard.join("config.json"), r#"{"model_type":"llama"}"#).unwrap();
    fs::write(zero_shard.join("model.safetensors"), b"").unwrap();

    let incomplete = custom.path().join("incomplete-mlx");
    create_mlx_dir(&incomplete);
    fs::write(incomplete.join("weights.safetensors.incomplete"), b"abc").unwrap();

    let part_file = custom.path().join("part-mlx");
    create_mlx_dir(&part_file);
    fs::write(part_file.join("weights.safetensors.part"), b"abc").unwrap();

    let bad_header = custom.path().join("bad-header");
    fs::create_dir_all(&bad_header).unwrap();
    fs::write(bad_header.join("config.json"), r#"{"model_type":"llama"}"#).unwrap();
    fs::write(
        bad_header.join("model.safetensors"),
        b"\x99\x00\x00\x00\x00\x00\x00\x00short",
    )
    .unwrap();

    let missing_index_shard = custom.path().join("missing-index-shard");
    create_mlx_dir(&missing_index_shard);
    fs::write(
        missing_index_shard.join("model.safetensors.index.json"),
        r#"{"weight_map":{"a":"model-00002.safetensors"}}"#,
    )
    .unwrap();

    let env = env_map(vec![(
        MODEL_DIRS_ENV,
        custom.path().to_string_lossy().into_owned(),
    )]);
    let snapshot = scan_local_models(
        home.path(),
        &data,
        &env,
        &test_hw(32),
        32.0,
        None,
        DiscoveryOptions::default(),
    );

    assert_eq!(snapshot.local_models.len(), 1);
    let found = &snapshot.local_models[0];
    assert_eq!(found.format, LocalModelFormat::Mlx);
    assert_eq!(found.engine, "local_mlx");
    assert_eq!(found.source, LocalModelSource::Custom);
    assert_eq!(found.display_name, "valid-mlx");
    assert_eq!(
        found.path,
        fs::canonicalize(&valid).unwrap().to_string_lossy()
    );
}

#[cfg(unix)]
#[test]
fn symlink_escape_unreadable_and_missing_dirs_are_handled_safely() {
    use std::os::unix::fs::{symlink, PermissionsExt};

    let home = tempfile::tempdir().expect("home");
    let data = home.path().join(".ltcai");
    let outside = tempfile::tempdir().expect("outside");
    let custom = tempfile::tempdir().expect("custom");

    let outside_gguf = outside.path().join("secret.gguf");
    write_minimal_gguf(&outside_gguf, "llama");
    let outside_mlx = outside.path().join("secret-mlx");
    create_mlx_dir(&outside_mlx);

    symlink(&outside_gguf, custom.path().join("escaped.gguf")).expect("symlink gguf");
    symlink(&outside_mlx, custom.path().join("escaped-mlx")).expect("symlink mlx");

    let unreadable = custom.path().join("unreadable");
    fs::create_dir_all(&unreadable).expect("mkdir");
    write_minimal_gguf(&unreadable.join("inside.gguf"), "llama");
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).expect("chmod 000");

    let safe_gguf = custom.path().join("safe.gguf");
    write_minimal_gguf(&safe_gguf, "llama");

    let missing_path = custom.path().join("does-not-exist");
    let combined_env = std::env::join_paths([custom.path(), missing_path.as_path()])
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let env = env_map(vec![(MODEL_DIRS_ENV, combined_env)]);

    let snapshot = scan_local_models(
        home.path(),
        &data,
        &env,
        &test_hw(32),
        32.0,
        None,
        DiscoveryOptions::default(),
    );

    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o755)).expect("restore perms");

    let paths: Vec<&str> = snapshot
        .local_models
        .iter()
        .map(|m| m.path.as_str())
        .collect();
    let safe_canonical = fs::canonicalize(&safe_gguf)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(paths, vec![safe_canonical.as_str()]);

    let settings = DiscoverySettings {
        custom_dirs: vec![custom.path().to_string_lossy().into_owned()],
        include_downloads: false,
    };
    assert!(validate_allowed_model_path(
        &custom.path().join("escaped.gguf").to_string_lossy(),
        home.path(),
        &data,
        &settings,
        &env,
        None,
    )
    .is_err());
    assert!(validate_allowed_model_path(
        &outside_gguf.to_string_lossy(),
        home.path(),
        &data,
        &settings,
        &env,
        None,
    )
    .is_err());
    assert!(validate_allowed_model_path(
        &safe_gguf.to_string_lossy(),
        home.path(),
        &data,
        &settings,
        &env,
        None,
    )
    .is_ok());
}

#[test]
fn custom_dirs_deduplicate_overlapping_paths_and_downloads_is_strictly_opt_in() {
    let home = tempfile::tempdir().expect("home");
    let data = home.path().join(".ltcai");
    let root = tempfile::tempdir().expect("root");
    let child = root.path().join("nested");
    fs::create_dir_all(&child).expect("child");
    write_minimal_gguf(&child.join("nested-model.gguf"), "llama");

    let downloads = home.path().join("Downloads");
    fs::create_dir_all(&downloads).expect("downloads");
    write_minimal_gguf(&downloads.join("dl-model.gguf"), "llama");
    create_mlx_dir(&downloads.join("dl-mlx-should-be-ignored"));

    let mut settings = DiscoverySettings::default();
    settings
        .apply_patch(
            DiscoverySettingsPatch {
                custom_dirs: Some(vec![
                    child.to_string_lossy().into_owned(),
                    root.path().to_string_lossy().into_owned(),
                    child.to_string_lossy().into_owned(),
                ]),
                ..DiscoverySettingsPatch::default()
            },
            home.path(),
        )
        .expect("patch");
    assert_eq!(settings.custom_dirs.len(), 1);
    assert_eq!(
        PathBuf::from(&settings.custom_dirs[0]),
        fs::canonicalize(root.path()).unwrap()
    );
    settings.save(&data).expect("save");

    assert!(validate_custom_dir("relative/path", home.path()).is_err());
    assert!(validate_custom_dir("/tmp/../etc", home.path()).is_err());
    assert!(validate_custom_dir("/", home.path()).is_err());

    let env = env_map(vec![]);
    let default_scan = scan_local_models(
        home.path(),
        &data,
        &env,
        &test_hw(32),
        32.0,
        None,
        DiscoveryOptions::default(),
    );
    assert_eq!(default_scan.local_models.len(), 1);
    assert_eq!(
        default_scan.local_models[0].source,
        LocalModelSource::Custom
    );
    assert!(!default_scan
        .scanned_roots
        .iter()
        .any(|r| r.source == LocalModelSource::Downloads));

    assert!(validate_allowed_model_path(
        &downloads.join("dl-model.gguf").to_string_lossy(),
        home.path(),
        &data,
        &settings,
        &env,
        None,
    )
    .is_err());

    let opted_in_scan = scan_local_models(
        home.path(),
        &data,
        &env,
        &test_hw(32),
        32.0,
        None,
        DiscoveryOptions {
            include_downloads_override: Some(true),
        },
    );
    assert_eq!(opted_in_scan.local_models.len(), 2);
    let dl_models: Vec<&DiscoveredModel> = opted_in_scan
        .local_models
        .iter()
        .filter(|m| m.source == LocalModelSource::Downloads)
        .collect();
    assert_eq!(dl_models.len(), 1);
    assert_eq!(dl_models[0].format, LocalModelFormat::Gguf);
    assert_eq!(dl_models[0].display_name, "dl-model");
}

#[test]
fn ollama_discovery_uses_tags_api_and_excludes_cloud_entries() {
    let tags = json!({
        "models": [
            {"name": "llama3.2:latest", "size": 2_000_000_000u64},
            {"name": "gemma4:cloud", "size": 0u64},
            {"name": "remote-only:latest", "remote_host": "https://example.invalid"}
        ]
    });
    let hw = test_hw(32);
    let (_, budget) = constrain_to_ram(hw.clone(), 32.0);
    let models = ollama_discovered_models(Some(&tags), &hw, 32.0, budget);
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "ollama:llama3.2:latest");
    assert_eq!(models[0].format, LocalModelFormat::Ollama);
    assert_eq!(models[0].engine, "ollama");
    assert_eq!(models[0].source, LocalModelSource::Ollama);
    assert_eq!(models[0].size_bytes, 2_000_000_000);
    assert_eq!(models[0].fit_status, FitStatus::Fits);
}
