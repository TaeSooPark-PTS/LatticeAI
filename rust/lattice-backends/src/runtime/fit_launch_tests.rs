use super::*;
use lattice_sys::{
    BandwidthFacts, CpuTopology, GpuDevice, IsaFeatures, MemoryFacts, OsInfo, PowerFacts,
    StorageFacts,
};

const GIB: u64 = 1024 * 1024 * 1024;

fn apple(ram_gib: u64) -> HardwareProfile {
    HardwareProfile {
        version: 1,
        fingerprint: "fit-launch".into(),
        os: OsInfo {
            family: "macos".into(),
            version: "26.0".into(),
            arch: "aarch64".into(),
        },
        chip: "Apple M5".into(),
        memory: MemoryFacts {
            total: ram_gib * GIB,
            available: Some(ram_gib * GIB * 3 / 4),
            compressed: Some(0),
            unified: true,
            gpu_working_set_limit: Some(ram_gib * GIB * 3 / 4),
            container_limit: None,
            pressure: None,
        },
        gpus: vec![GpuDevice {
            name: "Apple M5".into(),
            unified: true,
            dedicated_bytes: None,
        }],
        cpu: CpuTopology {
            performance_cores: 4,
            efficiency_cores: 6,
            logical: 10,
        },
        isa: IsaFeatures::default(),
        storage: StorageFacts::default(),
        bandwidth: BandwidthFacts {
            cpu_triad_gbps: Some(100.0),
            device_effective_gbps: Some(120.0),
        },
        power: PowerFacts::default(),
    }
}

fn mlx_dir(weight_gib: u64) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    let config = serde_json::json!({
        "model_type": "qwen3",
        "num_hidden_layers": 36,
        "hidden_size": 4096,
        "num_attention_heads": 32,
        "num_key_value_heads": 8,
        "head_dim": 128,
        "vocab_size": 151_936,
        "max_position_embeddings": 32_768,
        "quantization": {"bits": 4, "group_size": 64},
    });
    std::fs::write(dir.path().join("config.json"), config.to_string()).expect("config");
    let header = serde_json::json!({
        "model.layers.0.mlp.down_proj.weight": {
            "dtype": "U32",
            "shape": [4096, 1024],
            "data_offsets": [0, weight_gib * GIB],
        },
    })
    .to_string();
    let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
    bytes.extend_from_slice(header.as_bytes());
    std::fs::write(dir.path().join("model.safetensors"), bytes).expect("shard");
    dir
}

#[test]
fn mlx_fit_plans_a_model_that_fits_in_unified_memory() {
    let dir = mlx_dir(5);
    let plan = plan_mlx(apple(32), dir.path(), "mlx-community/fits-4bit", 32.0)
        .expect("fits")
        .expect("manifest");
    assert_eq!(
        plan.placement,
        crate::runtime::fit_planner::WeightPlacement::AllGpu
    );
    assert_eq!(plan.slots, 1);
    assert_eq!(
        plan.speculative,
        crate::runtime::fit_planner::SpeculativeChoice::None
    );
    assert!(!plan.explanation.ko.is_empty());
    assert!(!plan.explanation.en.is_empty());
}

#[test]
fn mlx_fit_refuses_an_oversized_model_with_an_actionable_explanation() {
    let dir = mlx_dir(40);
    let refusal =
        plan_mlx(apple(16), dir.path(), "mlx-community/huge-4bit", 16.0).expect_err("refused");
    let detail = refusal.detail();
    assert_eq!(detail["code"], "model_too_large");
    assert_eq!(detail["action"], "change_request");
    assert_eq!(detail["capability"], "model_fit");
    assert_eq!(detail["explanation"]["key"], "fit.refused.too_large");
    assert!(detail["explanation"]["ko"]
        .as_str()
        .is_some_and(|text| text.contains("GiB")));
    assert!(detail["explanation"]["en"]
        .as_str()
        .is_some_and(|text| text.contains("GiB")));
    assert_eq!(detail["reason"], detail["explanation"]["en"]);
    let models = detail["recommended_models"].as_array().expect("models");
    assert!(!models.is_empty());
    assert!(models
        .iter()
        .all(|model| model["id"].as_str().is_some_and(|id| !id.contains("huge"))));
}

#[test]
fn mlx_fit_skips_directories_without_a_readable_manifest() {
    let dir = tempfile::tempdir().expect("dir");
    let outcome = plan_mlx(apple(32), dir.path(), "x", 32.0).expect("not refused");
    assert!(outcome.is_none());
}

#[test]
fn the_ram_setting_only_ever_shrinks_the_detected_machine() {
    let (smaller, small_budget) = constrain_to_ram(apple(32), 8.0);
    assert_eq!(smaller.memory.total, 8 * GIB);
    assert!(smaller.memory.gpu_working_set_limit <= Some(6 * GIB));
    let (same, budget) = constrain_to_ram(apple(32), 64.0);
    assert_eq!(same.memory.total, 32 * GIB);
    assert!(budget > small_budget);
}

#[test]
fn recommendations_exclude_the_current_model_and_respect_ram() {
    let all = catalog_recommendations("local_mlx", 64.0, "");
    assert!(!all.is_empty() && all.len() <= 3);
    let first = all[0].id.clone();
    let without = catalog_recommendations("local_mlx", 64.0, &first);
    assert!(without.iter().all(|model| model.id != first));
    assert!(catalog_recommendations("local_mlx", 0.5, "").is_empty());
}

#[test]
fn a_model_that_fits_the_device_but_not_free_memory_asks_to_free_memory() {
    let dir = mlx_dir(14);
    let mut busy = apple(32);
    busy.memory.available = Some(6 * GIB);
    let refusal = plan_mlx(busy, dir.path(), "busy", 0.0)
        .expect_err("refused while memory is taken")
        .detail();
    assert_eq!(refusal["code"], "insufficient_memory");
    assert_eq!(refusal["action"], "free_memory");
    assert_eq!(refusal["retryable"], true);
    assert_eq!(refusal["explanation"]["key"], "fit.refused.memory_busy");
    assert!(refusal["explanation"]["ko"]
        .as_str()
        .is_some_and(|text| text.contains("다른 앱")));
    let busy_again = {
        let mut hw = apple(32);
        hw.memory.available = Some(6 * GIB);
        hw
    };
    let status = plan_mlx(busy_again, dir.path(), "busy", 0.0)
        .expect_err("refused")
        .status();
    assert_eq!(status, 503);
    let idle = plan_mlx(apple(32), dir.path(), "busy", 0.0).expect("idle fits");
    assert!(idle.is_some());
}

#[test]
fn a_model_larger_than_the_device_stays_too_large_even_when_memory_is_busy() {
    let dir = mlx_dir(40);
    let mut busy = apple(16);
    busy.memory.available = Some(2 * GIB);
    let refusal = plan_mlx(busy, dir.path(), "huge", 0.0).expect_err("too large");
    assert_eq!(refusal.status(), 422);
    assert_eq!(refusal.detail()["code"], "model_too_large");
}

#[test]
fn normal_memory_pressure_lets_a_device_fit_load_through_a_temporary_shortage() {
    let dir = mlx_dir(14);
    let mut switching = apple(32);
    switching.memory.available = Some(6 * GIB);
    switching.memory.pressure = Some(lattice_sys::MemoryPressure::Normal);
    let plan = plan_mlx(switching, dir.path(), "switch", 0.0)
        .expect("normal pressure loads")
        .expect("manifest");
    assert_eq!(plan.slots, 1);
    let mut strained = apple(32);
    strained.memory.available = Some(6 * GIB);
    strained.memory.pressure = Some(lattice_sys::MemoryPressure::Warning);
    let refusal = plan_mlx(strained, dir.path(), "switch", 0.0).expect_err("warning refuses");
    assert_eq!(refusal.detail()["code"], "insufficient_memory");
}
