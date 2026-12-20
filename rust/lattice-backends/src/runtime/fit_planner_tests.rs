use super::*;
use crate::runtime::hf_gguf::GgufSelection;
use lattice_model_manifest::{
    ArchSpec, ArtifactFormat, BytesByClass, LayerKind, ModalityAssets, MoeSpec, SpeculativeAssets,
    TokenizerFacts,
};
use lattice_sys::{
    BandwidthFacts, CpuTopology, GpuDevice, IsaFeatures, MemoryFacts, OsInfo, PowerFacts,
    StorageFacts,
};

fn fake_hw(ram_gib: u64, unified: bool, gpu_limit_gib: Option<u64>) -> HardwareProfile {
    HardwareProfile {
        version: 1,
        fingerprint: "test-hw".into(),
        os: OsInfo {
            family: "macos".into(),
            version: "15.0".into(),
            arch: "aarch64".into(),
        },
        chip: "Apple M5".into(),
        memory: MemoryFacts {
            total: ram_gib * 1024 * 1024 * 1024,
            available: Some((ram_gib * 3 / 4) * 1024 * 1024 * 1024),
            compressed: Some(0),
            unified,
            gpu_working_set_limit: gpu_limit_gib.map(|g| g * 1024 * 1024 * 1024),
            container_limit: None,
            pressure: None,
        },
        gpus: vec![GpuDevice {
            name: "Apple M5".into(),
            unified,
            dedicated_bytes: None,
        }],
        cpu: CpuTopology {
            performance_cores: 4,
            efficiency_cores: 6,
            logical: 10,
        },
        isa: IsaFeatures::default(),
        storage: StorageFacts {
            device: Some("disk0".into()),
            seq_read_gbps: Some(4.0),
            block_read_gbps: Some(3.2),
        },
        bandwidth: BandwidthFacts {
            cpu_triad_gbps: Some(110.0),
            device_effective_gbps: Some(110.0),
        },
        power: PowerFacts::default(),
    }
}

fn dense_manifest(weight_gib: u64, layers: usize, has_mtp: bool) -> ModelManifest {
    ModelManifest {
        digest: "dense".into(),
        format: ArtifactFormat::Gguf,
        arch: ArchSpec {
            architecture: "qwen3".into(),
            layers: vec![
                LayerKind::FullAttention {
                    kv_heads: 8,
                    head_dim: 128,
                };
                layers
            ],
            hidden: 4096,
            vocab: 151_936,
            trained_context: 32_768,
            moe: None,
            known: true,
        },
        bytes: BytesByClass {
            total_weight_bytes: weight_gib * 1024 * 1024 * 1024,
            shared_bytes: weight_gib * 1024 * 1024 * 1024,
            ..BytesByClass::default()
        },
        tokenizer: TokenizerFacts::default(),
        template: None,
        recommended_sampling: None,
        speculative_assets: SpeculativeAssets {
            has_mtp_tensors: has_mtp,
            ..SpeculativeAssets::default()
        },
        modality: ModalityAssets::default(),
        quant_bits_per_weight: 4.8,
    }
}

fn moe_manifest(shared_gib: u64, expert_gib: u64) -> ModelManifest {
    let total = (shared_gib + expert_gib) * 1024 * 1024 * 1024;
    ModelManifest {
        digest: "moe35b".into(),
        format: ArtifactFormat::Gguf,
        arch: ArchSpec {
            architecture: "qwen3moe".into(),
            layers: vec![
                LayerKind::FullAttention {
                    kv_heads: 4,
                    head_dim: 128,
                };
                48
            ],
            hidden: 2048,
            vocab: 151_936,
            trained_context: 131_072,
            moe: Some(MoeSpec {
                experts: 128,
                active: 8,
                shared: 0,
                expert_bytes: 2_650_000,
            }),
            known: true,
        },
        bytes: BytesByClass {
            total_weight_bytes: total,
            shared_bytes: shared_gib * 1024 * 1024 * 1024,
            expert_bytes: expert_gib * 1024 * 1024 * 1024,
            ..BytesByClass::default()
        },
        tokenizer: TokenizerFacts::default(),
        template: None,
        recommended_sampling: None,
        speculative_assets: SpeculativeAssets::default(),
        modality: ModalityAssets::default(),
        quant_bits_per_weight: 4.8,
    }
}

#[test]
fn dense_9b_fits_on_32gb_all_gpu_with_mtp_and_compiles_to_llama_plan() {
    let hw = fake_hw(32, true, Some(24));
    let manifest = dense_manifest(6, 36, true);
    let req = FitRequest {
        engine: FitEngine::LlamaCpp,
        model_budget_bytes: 22 * 1024 * 1024 * 1024,
        workload: WorkloadKind::Agent,
        preference: UserPreference::Balanced,
        p95_prompt_tokens: None,
        pressure_level: 0,
        recommendations: Vec::new(),
        min_context: None,
        companions: CompanionBudget::default(),
    };
    let plan = FitPlanner::plan(&hw, &manifest, &req).expect("plan");
    assert_eq!(plan.placement, WeightPlacement::AllGpu);
    assert!(plan.context_tokens >= 16_384);
    assert_eq!(plan.speculative, SpeculativeChoice::Mtp);
    assert!(!plan.explanation.en.is_empty());
    assert!(!plan.explanation.ko.is_empty());
    let llama = plan.to_llama_server_plan(PathBuf::from("m.gguf"), "qwen9b", 9000, None);
    assert_eq!(llama.ctx_tokens, plan.context_tokens);
    assert_eq!(llama.speculative, Some(Speculative::Mtp));
}

#[test]
fn moe_35b_uses_expert_tiering_on_16gb_device() {
    let hw = fake_hw(16, true, Some(10));
    let manifest = moe_manifest(1, 16);
    let req = FitRequest {
        engine: FitEngine::LlamaCpp,
        model_budget_bytes: 11 * 1024 * 1024 * 1024,
        workload: WorkloadKind::Chat,
        preference: UserPreference::Balanced,
        p95_prompt_tokens: None,
        pressure_level: 0,
        recommendations: Vec::new(),
        min_context: None,
        companions: CompanionBudget::default(),
    };
    let plan = FitPlanner::plan(&hw, &manifest, &req).expect("moe plan");
    assert!(matches!(
        plan.placement,
        WeightPlacement::ExpertCacheSsd { .. }
    ));
    assert!(plan.decisions.contains(&DecisionCode::ExpertsStreamed));
    assert!(plan.explanation.ko.contains("SSD"));
    assert_eq!(plan.speculative, SpeculativeChoice::None);
}

#[test]
fn measured_ngram_simple_speculation_is_the_dense_default_except_in_batch_mode() {
    let hw = fake_hw(32, true, Some(24));
    let manifest = dense_manifest(6, 36, false);
    let request = |workload| FitRequest {
        engine: FitEngine::LlamaCpp,
        model_budget_bytes: 22 * 1024 * 1024 * 1024,
        workload,
        preference: UserPreference::Balanced,
        p95_prompt_tokens: None,
        pressure_level: 0,
        recommendations: Vec::new(),
        min_context: None,
        companions: CompanionBudget::default(),
    };
    for workload in [WorkloadKind::Agent, WorkloadKind::Chat] {
        let plan = FitPlanner::plan(&hw, &manifest, &request(workload)).expect("plan");
        assert_eq!(plan.speculative, SpeculativeChoice::NgramSimple);
        let llama = plan.to_llama_server_plan(PathBuf::from("m.gguf"), "qwen9b", 9000, None);
        assert_eq!(llama.speculative, Some(Speculative::NgramSimple));
    }
    let batch = FitPlanner::plan(&hw, &manifest, &request(WorkloadKind::Batch)).expect("plan");
    assert_eq!(batch.speculative, SpeculativeChoice::None);
}

#[test]
fn oversized_dense_model_refuses_with_actionable_error_and_recommendations() {
    let hw = fake_hw(16, true, Some(10));
    let manifest = dense_manifest(40, 80, false);
    let rec = RecommendedModel {
        id: "qwen3.6-35b-a3b".into(),
        name: "Qwen 3.6 35B-A3B".into(),
        size_hint: "18 GB MoE".into(),
        kind: "chat".into(),
        size_bytes: 18 * 1024 * 1024 * 1024,
        license: "Apache-2.0".into(),
    };
    let req = FitRequest {
        engine: FitEngine::LlamaCpp,
        model_budget_bytes: 10 * 1024 * 1024 * 1024,
        workload: WorkloadKind::Chat,
        preference: UserPreference::Balanced,
        p95_prompt_tokens: None,
        pressure_level: 0,
        recommendations: vec![rec.clone()],
        min_context: None,
        companions: CompanionBudget::default(),
    };
    let refusal = FitPlanner::plan(&hw, &manifest, &req).expect_err("must refuse");
    assert_eq!(refusal.error.code, ActionCode::ModelTooLarge);
    assert_eq!(refusal.error.recommended_models, vec![rec]);
    assert!(refusal.explanation.ko.contains("메모리 예산"));
}

#[test]
fn budget_aware_gguf_selector_prefers_highest_fitting_quant_and_falls_back() {
    let files = vec![
        GgufCandidate {
            filename: "model-Q8_0.gguf".into(),
            size_bytes: Some(10 * 1024 * 1024 * 1024),
        },
        GgufCandidate {
            filename: "model-Q5_K_M.gguf".into(),
            size_bytes: Some(7 * 1024 * 1024 * 1024),
        },
        GgufCandidate {
            filename: "model-Q4_K_M.gguf".into(),
            size_bytes: Some(5 * 1024 * 1024 * 1024),
        },
    ];
    assert_eq!(
        select_gguf_for_budget(&files, 16 * 1024 * 1024 * 1024)
            .expect("16g")
            .filename,
        "model-Q8_0.gguf"
    );
    assert_eq!(
        select_gguf_for_budget(&files, 9 * 1024 * 1024 * 1024)
            .expect("9g")
            .filename,
        "model-Q5_K_M.gguf"
    );
    assert_eq!(
        select_gguf_for_budget(&files, 6 * 1024 * 1024 * 1024)
            .expect("6g")
            .filename,
        "model-Q4_K_M.gguf"
    );

    let no_sizes = vec![
        GgufCandidate {
            filename: "model-Q2_K.gguf".into(),
            size_bytes: None,
        },
        GgufCandidate {
            filename: "model-Q4_K_M.gguf".into(),
            size_bytes: None,
        },
    ];
    assert_eq!(
        select_gguf_for_budget(&no_sizes, 8 * 1024 * 1024 * 1024)
            .expect("fallback")
            .filename,
        "model-Q4_K_M.gguf"
    );
}

const GIB: u64 = 1024 * 1024 * 1024;

fn muse_manifest(weight_gib: u64) -> ModelManifest {
    let mut manifest = dense_manifest(weight_gib, 52, false);
    manifest.arch.architecture = "muse-glimmer".into();
    manifest.arch.trained_context = 1_048_576;
    manifest.arch.layers = (0..52)
        .map(|i| {
            if i % 4 == 3 {
                LayerKind::FullAttention {
                    kv_heads: 2,
                    head_dim: 128,
                }
            } else {
                LayerKind::SlidingAttention {
                    kv_heads: 2,
                    head_dim: 128,
                    window: 2048,
                }
            }
        })
        .collect();
    manifest
}

fn drafter(weight_gib: u64) -> DrafterBudget {
    DrafterBudget {
        weights_bytes: weight_gib * GIB,
        arch: ArchSpec {
            architecture: "dflash".into(),
            layers: vec![
                LayerKind::SlidingAttention {
                    kv_heads: 8,
                    head_dim: 128,
                    window: 2048,
                };
                5
            ],
            hidden: 4096,
            vocab: 151_936,
            trained_context: 1_048_576,
            moe: None,
            known: true,
        },
    }
}

fn muse_request(preference: UserPreference, companions: CompanionBudget) -> FitRequest {
    FitRequest {
        engine: FitEngine::LlamaCpp,
        model_budget_bytes: 22 * GIB,
        workload: WorkloadKind::Agent,
        preference,
        p95_prompt_tokens: None,
        pressure_level: 0,
        recommendations: Vec::new(),
        min_context: None,
        companions,
    }
}

#[test]
fn muse_glimmer_prefers_dflash2_on_a_32gb_m5_with_a_balanced_32k_context() {
    let hw = fake_hw(32, true, Some(24));
    let manifest = muse_manifest(16);
    let companions = CompanionBudget {
        drafter: Some(drafter(1)),
        mmproj_bytes: GIB / 2,
    };
    let plan = FitPlanner::plan(
        &hw,
        &manifest,
        &muse_request(UserPreference::Balanced, companions.clone()),
    )
    .expect("plan");
    assert_eq!(plan.speculative, SpeculativeChoice::DFlash2);
    assert_eq!(plan.slots, 1);
    assert_eq!(plan.context_tokens, 32_768);
    assert!(plan.estimated_memory_bytes > 17 * GIB + GIB / 2);
    let selection = GgufSelection {
        primary: PathBuf::from("/m/Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf"),
        mmproj: Some(PathBuf::from("/m/mmproj-Muse-Glimmer-1.5-30B-INT4.gguf")),
        dflash: Some(PathBuf::from(
            "/m/dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf",
        )),
        lora: None,
    };
    let llama = plan.to_llama_server_bundle(&selection, "muse", 9000);
    assert_eq!(
        llama.speculative,
        Some(Speculative::DFlash2 {
            model: PathBuf::from("/m/dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf")
        })
    );
    assert_eq!(llama.mmproj, selection.mmproj);
    assert_eq!(
        plan.to_llama_server_plan(selection.primary.clone(), "muse", 9000, None)
            .speculative,
        None
    );
    let quality = FitPlanner::plan(
        &hw,
        &manifest,
        &muse_request(UserPreference::Quality, companions),
    )
    .expect("quality");
    assert!(quality.context_tokens > 32_768);
}

#[test]
fn dflash2_falls_back_to_standard_speculation_when_the_drafter_cannot_fit() {
    let hw = fake_hw(32, true, Some(24));
    let manifest = muse_manifest(16);
    let oversized = CompanionBudget {
        drafter: Some(drafter(4)),
        mmproj_bytes: 0,
    };
    let plan = FitPlanner::plan(
        &hw,
        &manifest,
        &muse_request(UserPreference::Balanced, oversized),
    )
    .expect("fallback");
    assert_eq!(plan.speculative, SpeculativeChoice::NgramSimple);

    let mut batch = muse_request(
        UserPreference::Balanced,
        CompanionBudget {
            drafter: Some(drafter(1)),
            mmproj_bytes: 0,
        },
    );
    batch.workload = WorkloadKind::Batch;
    let plan = FitPlanner::plan(&hw, &manifest, &batch).expect("batch");
    assert_eq!(plan.speculative, SpeculativeChoice::None);

    let mut mlx = muse_request(
        UserPreference::Balanced,
        CompanionBudget {
            drafter: Some(drafter(1)),
            mmproj_bytes: 0,
        },
    );
    mlx.engine = FitEngine::Mlx;
    let plan = FitPlanner::plan(&hw, &manifest, &mlx).expect("mlx");
    assert_eq!(plan.speculative, SpeculativeChoice::None);
}

#[test]
fn companion_memory_and_explicit_minimum_context_are_accounted() {
    let hw = fake_hw(32, true, Some(24));
    let manifest = muse_manifest(16);
    let bare = FitPlanner::plan(
        &hw,
        &manifest,
        &muse_request(UserPreference::Balanced, CompanionBudget::default()),
    )
    .expect("bare");
    let with_mmproj = FitPlanner::plan(
        &hw,
        &manifest,
        &muse_request(
            UserPreference::Balanced,
            CompanionBudget {
                drafter: None,
                mmproj_bytes: GIB,
            },
        ),
    )
    .expect("mmproj");
    assert_eq!(
        with_mmproj.estimated_memory_bytes,
        bare.estimated_memory_bytes + GIB
    );
    let mut long = muse_request(UserPreference::Balanced, CompanionBudget::default());
    long.min_context = Some(65_536);
    assert_eq!(long.min_context_tokens(), 65_536);
    let plan = FitPlanner::plan(&hw, &manifest, &long).expect("long");
    assert!(plan.context_tokens >= 65_536);
}

#[test]
fn dflash2_serializes_without_the_snake_case_split() {
    assert_eq!(
        serde_json::to_value(SpeculativeChoice::DFlash2).expect("json")["kind"],
        "dflash2"
    );
    let parsed: SpeculativeChoice =
        serde_json::from_value(serde_json::json!({"kind": "dflash2"})).expect("parse");
    assert_eq!(parsed, SpeculativeChoice::DFlash2);
    let legacy: FitRequest = serde_json::from_value(serde_json::json!({
        "engine": "llama_cpp",
        "model_budget_bytes": 1,
        "workload": "chat",
        "preference": "balanced",
        "p95_prompt_tokens": null,
        "pressure_level": 0,
        "recommendations": []
    }))
    .expect("legacy request");
    assert_eq!(legacy.companions, CompanionBudget::default());
    assert_eq!(legacy.min_context, None);
}
