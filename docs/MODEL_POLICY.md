[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./MODEL_POLICY.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/MODEL_POLICY.md)

# Model Policy

Lattice AI v9.6.0 introduced a multimodal-first model policy that continues to guide model selection. The Brain is the durable product surface; model choice is a replaceable execution voice that must preserve source facts, memory proof, and model-continuity evidence.

## Recommendation Rules

- Recommend current-generation multimodal models only.
- Do not recommend text-only local models.
- Do not keep old same-family generations as compatibility fallback when a newer
  generation is available.
- Use small or quantized multimodal models for low-spec machines.
- Explain each recommendation in plain language.
- Show source facts before the model is used.

## Source Facts

Every recommended model must expose these fields in this order:

1. Maker country
2. Maker company
3. Run mode
4. Internet usage
5. Model name

## Current Families

- Gemma 4 (E2B / E4B / 12B / 26B A4B / 31B)
- Qwen3.6 (27B dense, 35B A3B MoE)
- Qwen3.5 (9B)
- GPT-OSS (20B, text only)
- LFM2.5 (2.6B, text only, multilingual)

Text-only families are listed because two RAM tiers need them: LFM2.5 is the
only entry that runs comfortably on 8GB, and GPT-OSS 20B is the most-downloaded
model in the catalog. Each entry states its own modality, so "reads pictures"
is never implied.

## Removed From Current Recommendation Catalogs

- Gemma 2 and Gemma 3 (Gemma 3's own repos are gated)
- Qwen2.5-VL and Qwen3-VL
- Llama 3.x and Llama 4 (Meta's repos are gated)
- Pixtral (vLLM-only, no `config.json` published)
- Phi Vision and Moondream2 (both repos are **gone from the Hub**)
- SmolLM, DeepSeek

## Two Lists, Not One

A model can be *offered* or merely *understood*:

- **Recommended** — current generation. Appears in the catalog, the RAM tiers
  and the download paths.
- **Recognised** — superseded but still real and still loadable. Never offered,
  never recommended, but kept in the registry so weights a user already
  downloaded keep their name, size and runtime profile instead of appearing as
  an unknown blob.

Models that no longer exist on the Hub, or that need credentials to fetch, are
deleted from both lists. Recognising something nobody can obtain is not
compatibility, it is noise.

Existing user data is not deleted by this policy. The current recommendation
surface changes so new users are not asked to choose between old and new model
generations.

## Verification

Entries of the catalog (`rust/lattice-backends/data/model_catalog.json`) are measured by hand against the public
Hugging Face API — existence, gated flag, canonical casing, `library_name`/tags,
config architecture, sibling files and their exact byte sum. No script does this at present.

The loadability verdict is therefore *static*: MLX library signal + a config
architecture with a loader in mlx-lm / mlx-vlm + community downloads. That means
"nothing published about this repo rules out a load", not "this loaded". The
loader plus the on-device smoke test remain the only authority on whether a
model really runs.

## Native ONNX retrieval

Chat-model selection and search assets are separate. The Rust host runs text embedding and reranking and loads a separate image/text encoder pair for image search. An administrator installs verified assets via `POST /harness/models/setup`; a query never downloads weights. Rebuild an index when its model or dimension changes. Keyword search works without a text model, and image search reports unavailability without the vision model. See [operations](OPERATIONS.md) for model files, SHA-256 checks, runtime settings, and endpoints.

## Hugging Face revisions and checksums

Catalog repositories use built-in commit pins. For other remote downloads, set
`LATTICEAI_HF_REVISIONS` to a comma-separated list of `org/repo=<40-character-commit-SHA>`
entries. Existing local paths and cached snapshots can be loaded offline.
A configured revision selects the matching snapshot.

`LATTICEAI_HF_ALLOW_UNPINNED=1` allows downloads from moving refs. It is off
by default. `LATTICEAI_HF_REQUIRE_PINNED=1` overrides that opt-in.

Managed downloads verify published Hub LFS SHA-256 digests when available.
Use `LATTICEAI_HF_SHA256` to configure additional expected digests as
`org/repo/file=<64-character-SHA-256>`. Use `LATTICEAI_HF_REQUIRE_SHA256=1`
to require available digests for managed downloads and cached weight checks.

Printed Korean scans use the bundled [PP-OCRv5 recognizer](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean). The host checks the SHA-256 of both model and dictionary before local inference. Upload a horizontal PNG or JPEG scan, or a scanned PDF with one JPEG per page. Processing covers up to eight eligible PDF pages and 64 text lines per page. Review complex layouts and low-confidence results manually.

## Local Model Auto-Discovery & Multi-Model Residency (v16.2.0)

Lattice AI 16.2.0 discovers existing local weights read-only without copying them into `~/.ltcai/hf-models`:

- **Discovery roots**: managed store (`~/.ltcai/hf-models`), Hugging Face cache (`HF_HUB_CACHE` / `HF_HOME` / `~/.cache/huggingface/hub`), LM Studio (`~/.lmstudio/models`, `~/.cache/lm-studio/models`), deduplicated custom watch folders (`<data_dir>/local_model_discovery.json` + `LATTICEAI_MODEL_DIRS`), and Ollama via its `/api/tags` HTTP API (never reading raw Ollama blobs and excluding cloud-tagged entries).
- **Strictly opt-in `~/Downloads`**: shallow `.gguf` scanning in `~/Downloads` is OFF by default and never executed on startup (avoiding unsolicited macOS TCC prompts). Enable it only via the Local Models UI switch (`include_downloads`), explicit rescan override, or `LATTICEAI_ALLOW_DOWNLOADS_MODELS=1`.
- **Format inspection**: GGUF files are inspected via header metadata, grouping split shards (`-00001-of-NNNNN.gguf`), excluding standalone auxiliaries (`mmproj-`, `mtp-`, `dflash-`, `eagle3-`, `lora`, secondary shards), and pairing `companion_mmproj`/`companion_lora`/`companion_dflash`. MLX directories are validated header-only (`config.json` with `model_type`, non-zero `.safetensors`, `model.safetensors.index.json` completeness, 8-byte header length + JSON header).
- **In-place loading & security**: `POST /models/load` accepts `path` to load validated external GGUF (`llamacpp`), MLX (`local_mlx`), or Ollama models directly, enforcing canonical root containment across the host, Python MLX worker, and OS sandboxes (HTTP `403` on outside paths, `..` traversal, symlink escapes, or non-opted-in `~/Downloads`).
- **Multi-model residency & LRU eviction**: `ResidencyTracker` sizes a local memory budget via `fit_planner` (`local_memory_budget_bytes`) so multiple small local models can stay simultaneously resident while `used_bytes + incoming_bytes <= budget_bytes` (honoring `LATTICEAI_MAX_LOCAL_MODELS` when explicitly set). Oldest least-recently-used models are automatically unloaded on budget overflow or single-model-server replacement. `TransitionGate` serializes load/unload/switch operations, cancels superseded in-flight loads, prevents orphan `llama-server` or MLX processes, and sends `keep_alive: 0` when unloading Ollama models.
- **Endpoints**: `GET /models?rescan=&include_downloads=`, `POST /models/local/rescan`, `GET`/`POST /models/local/settings`, `POST /models/load`, `POST /models/unload`, and `DELETE /models/unload/{*model_id}`, surfacing `loaded`, `evicted`, and `memory.{budget_bytes, used_bytes, resident_models}`.

## Opt-In Anthropic Resumable Messages Beta (v16.2.0)

For cloud users configuring Anthropic (`rust/lattice-backends/src/anthropic_resumption.rs`, `anthropic.rs`), long-running task resumption (`anthropic-beta: resumption-2026-10-08`) is strictly opt-in:

- **Off by default**: `ResumptionConfig` defaults to `enabled: false, long_running_task: false`. The beta header is never sent for normal chat, prewarm, or health checks — only when `enabled && long_running_task`.
- **Hard per-turn guardrails**: enforces `max_resumes` (default `3`), cumulative billed tokens (`max_cumulative_tokens`, default `Some(200_000)`), and optional `max_cumulative_cost_usd` (1h cache write 2.0x, cache read 0.1x), cleanly aborting with preserved partial output and `ResumptionCapReason` (`cap_hit_reason`).
- **Prompt cache & compatibility**: automatically selects 1-hour prompt cache TTL (`{"type": "ephemeral", "ttl": "1h"}`) when resumption is active (preserving 5-minute default otherwise), rejects combining `resumption` with `output_config`, and logs resume counts, token/cache totals, cost, and cap reasons via `tracing` and `ResumptionMetadata`.
