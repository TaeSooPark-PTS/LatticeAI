[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.5.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.5.0.md)

# Lattice AI v15.5.0 — Peak Local Engine

Release date: 2026-12-06

15.5.0 promotes the Rust harness (`ExecContext`, `InferenceGateway`, and sealed `HarnessRouter`) to the default local inference kernel, upgrades `llama.cpp` to `1.1.1` (build `12977`) with multimodal **Qwen4 35B A3B** (automatic Engram SSD lazy offload, split-GGUF filtering, and header-verified companion `--lora` detection), adds verified multi-turn MLX prompt caching and hardware-measured fit planning, and finishes the 52-crate layered workspace split with zero cross-crate re-export shims. See [Performance](../PERFORMANCE.md) for all measured M5, Linux, and Windows numbers and [Surface Parity](../SURFACE_PARITY.md) for per-surface coverage.

## Highlights

- **llama.cpp 1.1.1 (build 12977) & Multimodal Qwen4 35B A3B**: upgraded the pinned `llama-server` manifest (`llama_server_pin.json`) and opt-in `lattice-engine-sys` FFI binding to `1.1.1` (`build 12977`, commit `1579b0254`). Added multimodal **Qwen4 35B A3B** (`unsloth/Qwen4-35B-A3B-GGUF` / `mlx-community/Qwen4-35B-A3B-oQ4e-mtp`) to `model_catalog.json` and `models_catalog::probe` as the 48 GB+ flagship MoE recommendation while preserving 32 GB recommendations (`Qwen3.8 27B` / `Gemma 4 26B A4B`) and `Qwen3.6 35B A3B` compatibility. Added split-GGUF secondary-shard filtering (`-00002-of-00002.gguf` excluded from primary selection), automatic Qwen4 Engram SSD lazy offload (`--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`), and GGUF-header-verified companion `--lora` auto-detection (`general.type=adapter` / `adapter.type=lora`). Measured on Apple M5 32 GiB (`UD-IQ4_XS` + `mmproj-BF16.gguf` + `qwen4-35b-a3b-multilingual-fix.gguf`, temp `1.0`, `top_p 0.95`, `min_p 0.01`): `0/2,184` Hanzi characters across long-form Korean, accurate multimodal VLM image description, `266.9 ms` warm TTFT median (−88.2% vs cold), `630.2 tok/s` prefill, `34.62 tok/s` median decode, and `3.16 GB` peak `phys_footprint` (`5.61 GB` resident).
- **Default-on Harness Kernel & `lattice-engine` FFI Sidecar**: promoted `ExecContext`, `InferenceGateway`, sealed `HarnessRouter` (with `x-lattice-run-id` and request-drop cancellation), `CapabilityStore`, `ReasoningPlanner`, `ConstraintPlanner`, `EngineArbiter`, and `ComputeController` to the default execution path (`LATTICEAI_LEGACY_INFERENCE=1` remains as a one-release rollback switch). Enforced 9 static boundary rules via `cargo xtask harness-boundary` (0 blocking violations). Added `lattice-engine-sys` (`--features native-llama`) wired to `lattice-engine::sidecar`, verified for fork/rewind/state-restore parity and exact greedy token identity against `llama-completion` build 12977.
- **MLX Worker Prompt Caching, Fit Planning & Speculative Decoding**: verified WP1.4 MLX worker multi-turn prompt caching on M5 Metal GPU (`Llama-3.2-3B-Instruct-4bit` `mlx_lm` warm TTFT p50 `282.4 ms -> 116.3 ms`, −58.8%, 94.1% reuse; `mlx_vlm` APC added and measured separately on hybrid `Qwen3.8-27B-4bit` at −11.4% / 15.4% reuse). Extracted `lattice-model-manifest` with `cargo-fuzz` CI targets, wired hardware-measured `FitPlanner` (bilingual 422 `model_too_large` and 503 `insufficient_memory` guidance), set dense `ngram-simple` speculative decoding as default (3.96× on code edits, 72/72 identical), and verified WP1.2 real-model repetition loop rate (`0/323` = `0.000%`, `< 0.5%`).
- **Resource Governor, Compact Retrieval & 52-Crate Split**: introduced `lattice-resource` (`MemoryBudgetPlan`, `PressureLadder`, `MemoryLedger`, `CpuGovernor::spawn_cpu`, L3/L4 background scheduler pause, removing static `SYSTEM_RESERVE_MB`), flat HNSW vector blocks with streaming SQLite snapshots and optional `F16`/`I8` runtime precision, BM25 `u32` `SymbolTable` + CSR adjacency + typed search DTOs, and completed the 3-pass layered crate split retiring cross-crate re-export shims (52 workspace crates, 0 `xtask layers` warnings, critical path reduced from 170,186 / 60.2% to 70,106 / 22.7%).
- **Measured Benchmarks (`docs/PERFORMANCE.md`)**: published Phase 0 D4 KV quantization matrices (`Qwen3.6-35B-A3B-Q4_K_M` GGUF and `Llama-3.2-3B-Instruct-4bit` MLX), 25-task adaptive harness results (`Qwen3.5-9B` `20/25 -> 21/25`, `Qwen3.5-0.8B` `5/25 -> 10/25` +20.0pp), sustained 12-cycle mixed-load memory soak (`0` OOMs), and Phase 0 D5 allocator benchmarks across macOS (`system` returns 98.9% immediately), Linux (`mimalloc` −29.8% peak PSS / −34.1% settled PSS / +45.5% BM25 QPS vs `glibc`), and Windows (`system` returns 99.0% immediately vs `mimalloc` retaining `1,044.08 MiB`).

## Upgrade notes

- The Rust harness (`InferenceGateway` + `HarnessRouter`) is now enabled by default. Set `LATTICEAI_LEGACY_INFERENCE=1` only if you need the previous direct inference path during rollout.
- Qwen4 35B A3B requires `llama.cpp` 1.1.1 (build 12977) or newer (`brew upgrade llama.cpp` on macOS). On 32 GB machines, LatticeAI automatically enables `--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU` and loads any companion LoRA adapter GGUF present in the model directory (override with `LATTICEAI_LLAMACPP_LAZY_ENGRAM=off` or `LATTICEAI_LLAMACPP_LORA=off`).
- Cross-crate re-export shims (`lattice_core::{messages,redact,llm_http,db,paths,...}`, root glob re-exports) have been retired; Rust contributors should import directly from the owning crate (`lattice_base`, `lattice_store`, `lattice_inference`, `lattice_retrieval_engine`, `lattice_ingest_core`, `lattice_chat_core`, `lattice_supervisor`, `lattice_harness_support`, `lattice_platform_state`).

## Known limitations

- `mlx_vlm` automatic prefix caching on hybrid recurrent+attention VLMs (`Qwen3.8-27B-4bit`, 15.4% reuse) achieves lower reuse than pure-attention `mlx_lm` text caching (94.1% reuse).
- Direct `llguidance` C API integration inside `lattice-engine` and automatic UDS sidecar startup from `lattice-host` remain opt-in follow-up work.
- Physical 8 GiB / 16 GiB small-RAM MoE streaming (D2) and 2-hour mixed-load soak (§9.13) require dedicated physical small-RAM test hardware.

## Exact-Version Artifacts

- `dist/ltcai-15.5.0-py3-none-any.whl`
- `dist/ltcai-15.5.0.tar.gz`
- `ltcai-15.5.0.tgz`
- `dist/ltcai-15.5.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.5.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.5.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.5.0_x64_en-US.msi`
