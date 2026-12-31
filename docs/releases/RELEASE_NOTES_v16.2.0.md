[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v16.2.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v16.2.0.md)

# v16.2.0 — Trusted Local Workspace

2026-12-31

Lattice AI 16.2.0 focuses the product on a low-maintenance local model runtime experience: automatic read-only local model discovery (managed store, Hugging Face cache, LM Studio, Ollama API, custom folders, and strictly opt-in `~/Downloads`), budget-driven multi-model residency with LRU auto-eviction and serialized load/unload transitions, a refreshed Local Models Hub UI with per-model memory shares, hardened read-only external model root allowlists across the MLX worker and OS sandboxes, and strictly opt-in Anthropic Resumable Messages Beta support for long-running tasks. The Brain store remains at format 5. Back up the complete data directory before upgrading.

![Local Models Hub with multi-model memory bar and auto-discovery](../images/readme/en/models.jpg)

## Changes

- **Maintenance-mode focus on the local model runtime**:
  - Centers release work on reliable, low-maintenance local model discovery, residency, and sandboxed loading without adding unrelated cloud or agent bloat.
  - Preserves Brain store compatibility at `KG_DB_FORMAT_VERSION = 5` with zero schema migration required from `16.1.x`.
- **Local Model Auto-Discovery & Load-by-Path**:
  - `rust/lattice-backends/src/runtime/discovery.rs` and `discovery_scan.rs` discover local models read-only across `~/.ltcai/hf-models`, Hugging Face cache (`HF_HUB_CACHE` / `HF_HOME` / `~/.cache/huggingface/hub`), LM Studio (`~/.lmstudio/models`, `~/.cache/lm-studio/models`), deduplicated custom folders (`<data_dir>/local_model_discovery.json` + `LATTICEAI_MODEL_DIRS`), and Ollama via its `/api/tags` HTTP API (never reading raw Ollama blobs and excluding cloud-tagged entries).
  - `~/Downloads` (shallow-depth `.gguf` only) is **strictly opt-in** via persisted `include_downloads`, explicit rescan override, or `LATTICEAI_ALLOW_DOWNLOADS_MODELS`, and is never scanned on startup to avoid unsolicited macOS TCC prompts.
  - Reuses `lattice_model_manifest::gguf` to inspect GGUF headers, group split shards (`-00001-of-NNNNN.gguf`) with aggregated sizes and completeness checks, exclude standalone auxiliary weights (`mmproj-`, `mtp-`, `dflash-`, `eagle3-`, `lora`, secondary shards), and pair `companion_mmproj`, `companion_lora`, and `companion_dflash`.
  - Validates MLX directories via header-only inspection (`config.json` with `model_type`, non-zero `.safetensors`, `model.safetensors.index.json` completeness, 8-byte length + JSON header check without reading full weights, skipping `.incomplete`/`.part`/0-byte/invalid JSON).
  - Enforces bounded-depth/bounded-entry read-only traversal, canonical root containment, and visited-directory cycle guards.
  - `POST /models/load` supports loading external GGUF files/directories (`llamacpp`), MLX directories (`local_mlx`), and Ollama models directly by `path` without copying or downloading into `~/.ltcai/hf-models`, enforcing `validate_allowed_model_path` (HTTP `403` on outside paths, `..` traversal, symlink escapes, or non-opted-in `~/Downloads`).
- **Budget-Driven Multi-Model Residency & Serialized Lifecycle**:
  - `rust/lattice-backends/src/runtime/local_hub.rs` and `registry.rs` add `ResidencyTracker` and `fit_planner` memory budgeting (`local_memory_budget_bytes` via `fit_launch::constrain_to_ram`), allowing multiple small local models to remain resident simultaneously while `used_bytes + incoming_bytes <= budget_bytes` (honoring explicit `LATTICEAI_MAX_LOCAL_MODELS` when configured).
  - Automatically unloads least-recently-used (LRU) local models only on budget overflow or single-model-server replacement, returning `loaded`, `evicted`, and `memory.{budget_bytes, used_bytes, resident_models}` with normalized `local_mlx:` / `llamacpp:` / `ollama:` IDs.
  - `TransitionGate` serializes load, unload, and switch operations: loading model B while model A is in-flight cancels and cleans up A before starting B; double-click unload is serialized and idempotent; orphan `llama-server` and MLX worker processes are prevented; Ollama unload sends `keep_alive: 0`.
  - Added and expanded runtime endpoints: `POST /models/local/rescan`, `GET`/`POST /models/local/settings`, `POST /models/unload`, `DELETE /models/unload/{*model_id}`, `POST /models/load` (`path`), and `GET /models?rescan=&include_downloads=`, forwarding `LATTICEAI_MODEL_DIRS` and `LATTICEAI_ALLOW_DOWNLOADS_MODELS` in `worker_env.rs`.
- **Local Models Hub UI (EN/KO)**:
  - `frontend/src/features/library/LocalModelsSection.tsx`, `libraryDomain.ts`, `hooks/useLocalModels.ts`, and `api/localModels.ts` surface loaded models at the top with a total `used / budget` memory progress bar, per-model resident chips showing individual memory shares and per-model Unload buttons, and LRU auto-eviction notices.
  - Adds one-click Load/Unload with transition spinners, source/format/size/fit badges, Rescan, an off-by-default `~/Downloads` opt-in switch, custom folder Add/Browse/Remove controls, collapsible recommendation catalog below, `::owner` and bare-MLX ID normalization, and full EN/KO i18n at 100% Vitest coverage within the 150 KiB initial JS gzip budget.
- **Read-Only External Model Root Allowlist (MLX Worker & OS Sandboxes)**:
  - `latticeai/worker_app.py` adds LM Studio roots, `LATTICEAI_ALLOW_DOWNLOADS_MODELS`, and live re-read of `<LATTICEAI_DATA_DIR|$HOME/.ltcai>/local_model_discovery.json` on `/mlx/load`, canonicalizing via `os.path.realpath` and rejecting `/`, relative/`..` entries, symlink escapes, outside paths, and non-opted-in `~/Downloads`.
  - `rust/lattice-base/src/sandbox_cmd.rs` adds `ExternalModelRootsConfig`, `resolve_read_only_model_roots`, `validate_external_model_path`, `bwrap_ro_bind_args`, and `seatbelt_read_only_rules`.
  - `rust/lattice-sandbox/src/seatbelt.rs` (`validated_external_model_roots`, `render_with_model_roots`) grants external model roots read-only (`file-read*` + scoped `file-read-metadata`, never `file-write*` or `process-exec`), and `rust/lattice-sandbox/src/linux_bwrap.rs` (`build_bwrap_spec_with_model_roots`) mounts them strictly via `--ro-bind` (never `--bind`).
- **Opt-In Anthropic Resumable Messages Beta (`resumption-2026-10-08`)**:
  - `rust/lattice-backends/src/anthropic_resumption.rs` and `anthropic.rs` add `ResumptionConfig` (default `enabled: false`, `long_running_task: false`), `PromptCacheTtl`, `ResumptionCapReason`, `ResumptionMetadata`, `ResumableGenerationResponse`, `AnthropicBackend::with_resumption`, `generate_with_resumption`, and `generate_for_task`.
  - Sends `anthropic-beta: resumption-2026-10-08` **only** when `enabled && long_running_task` (strictly OFF by default and OFF for normal chat, prewarm, and health checks).
  - Enforces hard `max_resumes` (default `3`), cumulative billed token cap (`max_cumulative_tokens`, default `Some(200_000)`), and optional cumulative USD cost cap (`max_cumulative_cost_usd`, accounting for 1h cache write 2.0x and cache read 0.1x), stopping cleanly with preserved partial output and `cap_hit_reason`.
  - Uses 1-hour prompt cache TTL (`{"type": "ephemeral", "ttl": "1h"}`) when resumption is active (keeping 5-minute default otherwise), preserves the `resumption` + `output_config` incompatibility guard, and records resume counts, token/cache totals, cost, and cap reasons via `tracing` and `ResumptionMetadata`.

## Data Compatibility & Rollback

The Brain store retains format 5. Before upgrading, stop the host and back up the complete data directory, including sidecar databases and attachments. Keep the earlier installer; restore the complete pre-upgrade backup before attempting a downgrade.

## Building from Source & Verification

Use Python 3.11+, Node.js 22.12+, Rust 1.100.0 (including `wasm32-unknown-unknown`) and platform native build tools. Run `npm ci`, build assets, and run the repository gates (`cargo xtask bump-version --check`, `cargo xtask layers`, `npm run rust:lint`, `npm run test:frontend:coverage`, `npm run check:bundle`, `npm run lint`, `npm run docs:check-current`, `npm run docs:check-links`, `npm run docs:check-languages`).
