[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./docs/ko/RELEASE_NOTES.md)

# [v16.2.0 - Trusted Local Workspace] (2026-12-31)

Lattice AI 16.2.0 focuses on a low-maintenance local model runtime experience: automatic read-only local model discovery (managed store, Hugging Face cache, LM Studio, Ollama API, custom watch folders, and strictly opt-in `~/Downloads`), budget-driven multi-model residency with LRU auto-eviction and serialized load/unload transitions, a refreshed Local Models Hub UI with per-model memory shares, hardened read-only external model allowlists across the MLX worker and OS sandboxes, and opt-in Anthropic Resumable Messages Beta support for long-running tasks. The Brain store remains at format 5. Back up the complete data directory before upgrading.

[Release notes](docs/releases/RELEASE_NOTES_v16.2.0.md).

# [v16.1.3 - Trusted Local Workspace] (2026-12-30)

Lattice AI 16.1.3 hardens sandbox network isolation and desktop execution paths, tightens backend and worker error handling, reduces GitHub Actions release cache pressure, and adds opt-in CRAG web search fallback and opt-in local LLM query rewriting for low-recall turns. The Brain store remains at format 5. Back up the complete data directory before upgrading.

[Release notes](docs/releases/RELEASE_NOTES_v16.1.3.md).

# [v16.1.2 - Trusted Local Workspace] (2026-12-29)

Lattice AI 16.1.2 hardens the local workspace and improves memory use. Workspace state is read and written in individual SQLite records; review counts reuse a single snapshot and search avoids redundant scoring buffers. File proposals check exact base content and workspace ownership, cloud requests cannot override the saved local-only policy, and interrupted restores retain recovery material. Korean keyword analysis, model lifecycle, chat context limits, and desktop input and tray behavior are improved. The Brain store remains at format 5. Back up the complete data directory before upgrading.

The Linux desktop single-instance plugin now resolves `zbus` and `zbus_macros` 5.19.1 rather than 5.19.0, addressing RUSTSEC-2026-0724. Native Linux desktop and vault paths already use patched `zbus` 6.9.0. Both paths remain enabled.

[Release notes](docs/releases/RELEASE_NOTES_v16.1.2.md).

# [v16.1.1 - Trusted Local Workspace] (2026-12-27)

Lattice AI 16.1.1 is a security release of the **Trusted Local Workspace** line. It moves the libraries for signatures, JSON and fonts to versions without known vulnerabilities. It also keeps the records of several accounts on one computer apart. Device keys, signatures and stored data stay valid, and the Brain store stays on `KG_DB_FORMAT_VERSION = 5`. Everything of 16.1.0 is still in the app; see its [release notes](docs/releases/RELEASE_NOTES_v16.1.0.md).

[Release notes](docs/releases/RELEASE_NOTES_v16.1.1.md).

# [v16.1.0 - Trusted Local Workspace] (2026-12-27)

Lattice AI 16.1.0, **Trusted Local Workspace**, makes what the app stores, runs and sends easier to check. Agent runs can be taken back and each changing step is proven in the audit chain. The Library lists 47 signed packs that run in a sandbox on macOS and Linux. Voice conversations and meeting notes run on the computer. A decision ledger, questions about a past day and what-if branches keep the evidence as it was. The data folder can be encrypted and two of your own computers can be paired. The Brain store moves to `KG_DB_FORMAT_VERSION = 5`: an older store is copied and the copy verified before the upgrade, and 16.0.0 cannot open an upgraded store.

[Release notes](docs/releases/RELEASE_NOTES_v16.1.0.md).

# [v16.0.0 - Spatial Intelligence Studio] (2026-12-20)

Lattice AI 16.0.0 introduces **Spatial Intelligence Studio**: a full UI/UX overhaul across all 10 Web Studio screens, a Three.js PBR 3D Knowledge Explorer powered by 7 deterministic Blender 5.3.1 `.glb` assets, live chat `event: retrieval_edges` SSE beam tracing, 12 `/api/spatial/*` routes with pure-Rust `.glb` and governed OS-sandboxed Blender 5.3.1 `.blend` exports, native **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** speculative decoding (`--spec-type draft-dflash2`) with `POST /models/fit` and `MmprojCompatCache`, zero-worker native `ChatWorker` routing with clean `llama-server` shutdown reaping, and the bilingual 28-crate ownership & change-impact map (`docs/CRATE_MAP.md`). Existing Brain data stays on `KG_DB_FORMAT_VERSION = 4` with additive trigger-free spatial tables.

[Release notes](docs/releases/RELEASE_NOTES_v16.0.0.md).

# [v15.9.0 - Lean 28-Crate Core & Native Engine] (2026-12-14)

The Rust workspace contains 28 crates with explicit ownership: `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle and routing, and `lattice-harness` owns governed orchestration. Studio, CLI, desktop and extensions use the Rust host; Python remains the optional MLX compute worker. Model assets require explicit installation and SHA-256 verification. Queries never download models.

This release audits all source languages, removes unused frontend exports and legacy CSS, unused worker wrappers, an unused editor write helper, obsolete vendor bundles and unused Cargo dependencies. Registered browser handlers, operator benchmarks, recovery paths and native engine APIs remain available. Existing Brain data needs no new migration for this cleanup. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

[Release notes](docs/releases/RELEASE_NOTES_v15.9.0.md).

# [v15.8.0 - Verified Runtime & Studio] (2026-12-13)

Users, sessions, invitations, permissions, hooks, agents, MCP, SSO, VPC and funnel state use revisioned rows in a private `local_state.sqlite`. Existing JSON is imported on first read, with compatibility mirrors on writes. Session keys are hashed before persistence. This database includes authentication state and stays outside shared Brain exports. Stop the host and back up the entire data directory for a consistent recovery. Restore the database and mirrors together.

Supply a reference passage with the multi-agent goal. The run model receives that passage. The source badge requires the verifier to cite the builder and the local grounding engine to support every detected claim in the builder answer. Check the authenticity of the reference yourself. Missing evidence or conflicting numbers require review.

Enter the input price on an approval card to estimate plan input cost and inspect the planned tool count. In the run inspector, select a trace.v2 file from the same run to replay steps and compare status, attempts and receipt counts with the current checkpoint. Replay executes no tools. Settings shows host reachability and the workspace network mode. Cloud-enabled chat can preview the outgoing context before sending.

Printed Korean scans use the bundled [PP-OCRv5 recognizer](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean). The host checks the SHA-256 of both model and dictionary before local inference. Upload a horizontal PNG or JPEG scan, or a scanned PDF with one JPEG per page. Processing covers up to eight eligible PDF pages and 64 text lines per page. Review complex layouts and low-confidence results manually.

Explain Selection sends the filename and selection to the authenticated `/agents/api/code/outline` endpoint. Rust parses the selection with the matching grammar. The chat prompt requests inline citations using those line ranges. Check model-generated line references against the original text.

Download a diagnostic report in Studio to inspect cache counters and recent redacted logs. Review the report before sharing it. HNSW now locks and updates graphs independently.

On first use a SQLite transaction splits the old state into `workspace_fields` and `workspace_entries`. The `workspace_os_state` view accepts legacy reads and writes. The original rows remain in `workspace_os_legacy`. Back up before upgrading and restore that backup when reverting.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

[Release notes](docs/releases/RELEASE_NOTES_v15.8.0.md).

# [v15.7.0 - Verified Runtime & Studio] (2026-12-13)

- Release CI, npm host provisioning & Linux crate coverage: `scripts/verify_release_ci.mjs` verifies exact checkout tree-SHA identity and complete CI job attempts before tagging or CD; `scripts/postinstall.mjs` & `bin/ltcai.js` enforce signed host manifests, 5-target parity, and versioned caches; `scripts/check_rust_ci.mjs` enforces 52/52 Rust crate coverage on Linux; and `dependency-audit.yml` adds Rust/Tauri/VS Code CycloneDX SBOMs alongside Windows signing/verification in `release.yml`.
- Multi-agent ownership isolation, evidence-backed verification & Cloud key hardening: `multi_agent_registry.rs` binds owner/workspace scope with 500ms SSE revocation and preserved stop handles; `multi_agent_verify.rs` separates `live`/`mock`/`unavailable`/`error` and requires live evidence, source citations, tool receipts, and conflict resolutions; and `keyref.rs` verifies keychain read-back, explicit `allow_file_fallback` (`0600`), serialized saves, no key carry-over, and secret-free `key_storage` diagnostics.
- Unified runtime context, module splits & inference governance: unified `ExecContext`/`InferencePort` injection and immutable settings; split `servers.rs`, `runtime_api.rs`, and `orchestrator.rs` below 1,000 lines; and added token/cost/KV memory admission governance plus 100-cycle cancellation recovery tests.
- Korean ingestion, search quality & Studio UX: added synthetic `.hwp`/`.hwpx` corpus and fuzz targets; improved 320-query retrieval to 1.000 Recall@5 and 0.919 MRR (0 workspace leaks) plus offline ONNX neural evaluation; surfaced truncation, pending OCR, trial failures, and XLSX Evidence sheets with keyboard-only controls; and gated PostgreSQL planning behind admin consent.

[Release notes](docs/releases/RELEASE_NOTES_v15.7.0.md).

# [v15.6.0 - Complete Local Studio] (2026-12-12)

- Full-length document ingestion & native `.hwpx`/`.hwp`: lifted the 50,000-character parse ceiling via `native_parse_full` (`4,000,000`-char ceiling, `64 MiB` input limit, explicit `truncated` metadata, full PDF page extraction), added pure-Rust `.hwpx` (OWPML XML paragraphs + tables) and `.hwp` 5.0 (OLE2/CFB `BodyText/Section*` raw-deflate UTF-16LE) parsers in `lattice-ingest-pipeline`, raised `DEFAULT_MAX_FILE_BYTES` from `4 MB` to `32 MB` across all 37 watched extensions, and wired `.hwpx`/`.hwp` MIME/magic sniffing in `lattice-ingest`.
- Complete Web Studio authoring & Cloud API key UI: added keychain-backed `POST /api/cloud/config` and `DELETE /api/cloud/config` with `CloudProviderConfigForm` in `NetworkBoundaryPanel`, full Teach-a-Task authoring (`TaughtTaskStudio.tsx`: create, draft rules from corrections, run trials, activate, rollback), interactive `WhatIfPanel` in **Work → Workflows**, and pruned dead Postgres Scale-mode and Private VPC cards from System views (100.00% frontend coverage preserved).
- Task-spec hardening, live multi-agent & neural RAG eval: hardened `lattice-core::task_spec::draft` against obfuscated EN/KO prompt injection and generalized correction rules across units, dates, honorifics, and quotes; wired `lattice-platform-tools` multi-agent runs to live local models via `WorkerClient::llm` with deterministic fallback; and added `evaluate_versioned_dataset_retrieval_with_embeddings` for real non-hash embeddings in `lattice-retrieval-eval`.
- Packaging, Tauri bounded port fallback & safety comments: added SHA-256-verified `scripts/postinstall.mjs` binary hydration for `npm install -g ltcai`, bounded production Tauri loopback fallback across `127.0.0.1:4825..=4834` (10 explicit CSP/capability origins, zero wildcards), Rust `// SAFETY:` & `///`/`//!` doc-comment support in `scripts/check_no_comments.mjs`, and refreshed VS Code extension setup docs.

[Release notes](docs/releases/RELEASE_NOTES_v15.6.0.md).

# [v15.5.0 - Peak Local Engine] (2026-12-06)

- Local LLM engine & multimodal Qwen4 35B A3B: upgraded pinned `llama.cpp` and `lattice-engine-sys` FFI to `1.1.1` (build `12977`, commit `1579b0254`), added multimodal **Qwen4 35B A3B** as the 48 GB+ flagship MoE recommendation (preserving 32 GB `Qwen3.8 27B` / `Gemma 4 26B A4B` and `Qwen3.6 35B A3B` compatibility), added split-GGUF secondary-shard filtering, automatic Engram SSD lazy offload (`--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`), and header-verified companion `--lora` detection (`0/2,184` Hanzi in Korean long-form, VLM verified, `266.9 ms` warm TTFT median, `630.2 tok/s` prefill, `34.62 tok/s` median decode, `3.16 GB` peak `phys_footprint` on M5 32 GiB).
- Default-on Harness Kernel & `lattice-engine` FFI sidecar: `ExecContext`, `InferenceGateway`, sealed `HarnessRouter`, `CapabilityStore`, `ReasoningPlanner`, `ConstraintPlanner`, `EngineArbiter`, and `ComputeController` now govern the default inference path (`cargo xtask harness-boundary` 9 rules, 0 blocking violations), alongside the opt-in `lattice-engine-sys` (`--features native-llama`) FFI sidecar verified against `llama-completion` build 12977.
- MLX prompt caching, fit planning & speculative decoding: verified M5 Metal GPU WP1.4 MLX prompt caching (`Llama-3.2-3B-Instruct-4bit` warm TTFT p50 −58.8%, 94.1% reuse; `mlx_vlm` APC added), `lattice-model-manifest` fuzz-hardened header parser, hardware-measured `FitPlanner` with bilingual 422/503 guidance, `ngram-simple` speculative decoding default (3.96× on code edits, 72/72 identical), and WP1.2 loop rate `0/323` (`0.000%`).
- Memory governor, compact retrieval & 52-crate split: added `lattice-resource` (`MemoryBudgetPlan`, `PressureLadder`, `MemoryLedger`, `CpuGovernor::spawn_cpu`), compact HNSW/BM25 representations, and retired cross-crate re-export shims across 52 crates (critical path 70,106 lines / 22.7%, 0 layer warnings). Published Phase 0 D4 KV matrices and macOS/Linux/Windows Phase 0 D5 allocator benchmarks in `docs/PERFORMANCE.md`.

[Release notes](docs/releases/RELEASE_NOTES_v15.5.0.md).

# [v15.4.0 - Teach by Example] (2026-12-03)

- Teach by example: `lattice-core::task_spec` stores versioned task specs (draft → trial → active → retired, owner-only edits, model-proposed rules refused), activates a revision only after its trial cases pass, pins the revision on every run, and rolls back to the previous active revision. The field adjudicator checks values against source sentences, reports unsupported owners as undecided, cross-checks amounts, refuses instructions found inside documents, and retries only the failed fields once. Nine `/api/brain/task-specs/*` routes ship with OpenAPI contracts, corrections are recorded in `knowledge_corrections`, and active rules are projected as `skill.*` packages under `data_dir/task_skills` for the agent catalog, the harness registry, and MCP (installed skills always win a name collision). The Web app adds **Work → Recipes → Taught tasks** with rollback.
- Numbers and what-if: `lattice-core::numeric` normalizes thousands separators, Korean unit multipliers (thousand, ten thousand, hundred million, trillion), accounting negatives, and signs into exact fixed-point decimals for grounding, and `ComputedReceipt` makes a Rust-computed value first-class evidence. `lattice-core::scenario` with `/api/brain/whatif/*` computes break-even points and rankings and holds back mismatched units or currencies; scenarios live in `whatif_scenarios`, separate from the fact graph. `lattice-render::xlsx` adds multi-sheet workbooks, exact `Cell::Fixed` values with per-precision number formats, and an Evidence sheet.
- Harness: weak models get `ToolCallingMode::Guided` (numbered menu plus one-line arguments, refusing to invent required arguments) as the last cascade step, and a plain-text reply is no longer promoted to a final answer. The measurement contract (`lattice-harness-api::measurement`) records signals with observation counts, expiry, and cache keys, and the backend prober scores a numbered-choice trial with the agent parser. `/harness/run` resolves the workspace and viewer so retrieval never returns another user's private document, and `skill.*` / `mcp.*` catalog tools are projected read-only into the harness registry.
- Durable workflows can hand off to another model: `kernel::workflow::handoff` builds a SHA-256-bound `lattice.workflow.handoff.v1` checkpoint of completed steps, open questions, evidence nodes, and approval receipts, and `DurableWorkflowStore::accept_handoff` refuses a tampered, foreign, or diverged run.
- Memory and retrieval: harness memory promotions and reinforced supersessions are staged in `memory_reviews` and applied only on approval; recall filters in SQL and keeps a bounded top-k. Collection runs persist in `collection_runs` (local-only, 128 per owner) and report `change { first_run, changed, added, removed }` across restarts. Structure overlay nodes inherit `private` visibility.
- Ingestion: PDF parsing walks nested form XObjects, counts image regions and broken glyphs, and classifies each page and the document as text, scanned, mixed, or empty; scanned pages request OCR from a provider injected with `LocalFilesState::with_ocr_provider` (no OCR engine ships). Folder jobs checkpoint a plan and a page cursor, and `job_resume` continues an interrupted job from the last completed path.
- Runtime: unloading the last llama.cpp or vLLM model stops the server process the host started (`process_released`). `ltcai` installs the Python MLX worker only on Apple Silicon with `LATTICEAI_ENABLE_MLX=1` and runs with zero Python processes elsewhere. The MLX worker streams tokens incrementally, passes system prompts to `mlx_vlm`, applies temperature and stop sequences, and serializes Metal calls. `.latticebrain` backups now include the durable-workflow and harness-memory databases and ledger row counts, verified by checksum and restored with a pre-restore snapshot.
- Documentation: the surface parity matrix replaces the retired Telegram bot column with the CLI and MCP surfaces.

[Release notes](docs/releases/RELEASE_NOTES_v15.4.0.md).

# [v15.3.1 - Native Runtime, Living Studio] (2026-12-02)

- Routes every sandboxed run through the Rust harness: the new `lattice-harness-api` `sandbox` contract (`SandboxIsolation`, `SandboxReport`, `SandboxViolation`, `SandboxExecutor::isolation()`, `ExecResult.isolation` / `diagnostics`) and `lattice-harness::sandbox::GovernedSandbox` refuse runs whose filesystem, network, or process-limit isolation cannot be enforced (`sandbox_denied`) and classify violations; `GET /harness/status` reports `sandbox` readiness.
- Linux `bwrap` now installs a real seccomp-bpf filter (x86_64/aarch64) through a sealed `memfd` passed as `--seccomp <fd>`. 15.3.0 declared seccomp but passed no filter. `loopback_only` keeps a private network namespace, and output over `max_output_bytes` is spooled with handles.
- Windows children are created suspended and resumed only after a checked `AssignProcessToJobObject`; a failed assignment terminates them. Each run uses its own AppContainer profile with minimal, revoked-after-run ACLs on the read/write roots and no network capabilities when the network is denied. Oversized output is spooled.
- `EmbeddedSlot::load()` serializes loads with `load_lock`, keeps `snapshot()` / `acquire()` non-blocking while weights load, resets `starting` through a drop guard on cancellation, and discards weights when an engine is turned off mid-load. `EngineTogglesCard` surfaces toggle failures through the actionable error dialog with retry.

[Release notes](docs/releases/RELEASE_NOTES_v15.3.1.md).

# [v15.3.0 - Native Runtime, Living Studio] (2026-12-02)

- Completes the full Rust-native migration across `lattice-core`, `lattice-ingest`, `lattice-backends`, `lattice-harness`, and `lattice-host`, adding native `whisper-rs` + `symphonia` ASR and `pdfium-render` PDF + table extraction, deleting `lattice_brain/` and `scripts/*.py`, and reducing `latticeai/` to the minimal 6-route Apple Silicon MLX inference worker with explicit On/Off lifecycle.
- Adds global harness unified engine On/Off (`GET /harness/engines`, `POST /harness/engines/{engine}/{on|off}`) with per-engine memory usage and On/Off toggles in `BrainVitalPill.tsx`, `System.tsx`, and `HarnessPanel.tsx`.
- Adds Linux `bwrap` and Windows Job Object / AppContainer sandbox executors in `rust/lattice-sandbox` and consolidates static/version/release checks into `rust/xtask` (`cargo xtask`).

[Release notes](docs/releases/RELEASE_NOTES_v15.3.0.md).

# [v15.2.1 - Native Runtime, Living Studio] (2026-12-01)

- Adds automated Windows NSIS (`.exe`) and MSI (`.msi`) Tauri desktop installers (`windows-installer` job in `.github/workflows/release.yml` using `src-tauri/tauri.windows.conf.json`) alongside macOS Apple Silicon DMG, VS Code extension (`.vsix`), PyPI, and npm packages.
- Stages and verifies `.sha256` sidecars and `SHA256SUMS-15.2.1.txt` for both Windows installer formats in `scripts/stage_release_assets.py` and `scripts/validate_release_artifacts.py`.
- Regenerates `output/release/v15.3.0` release evidence and synchronizes manifests and English/Korean documentation to `15.2.1`.

[Release notes](docs/releases/RELEASE_NOTES_v15.2.1.md).

# [v15.2.0 - Native Runtime, Living Studio] (2026-12-01)

- Adds native ONNX image captioning (`POST /harness/images/caption`) and text-to-image generation (`POST /harness/images/generate`) with SHA-256 verified model catalogs, modality status, policy/kill-switch gates, and output verification while keeping text search independent.
- Introduces the structured `ActionableError` contract and background model setup progress/cancellation endpoints paired with the unified bilingual (`ko`/`en`) `ActionableErrorDialog` (live progress, SHA-256 verification, automatic retry, and 1-click non-model remediation without raw HTTP 503/500 or stack traces).
- Removes the unused legacy `latticeai/services/p_reinforce.py` module and updates generated OpenAPI types.

[Release notes](docs/releases/RELEASE_NOTES_v15.2.0.md).

# [v15.1.0 - Native Runtime, Living Studio] (2026-12-01)

- Introduces an opt-in, model-agnostic Rust harness for model backends, retrieval, memory, constrained execution, macOS interaction, IPC, and evaluation.
- Removes the Python torch search stack, Python pointer control, and duplicated tool governance. The Rust host runs text and image embedding and text reranking through ONNX Runtime. Install verified model files explicitly before enabling vector search and rebuild indexes for the new model. Image search is supported; image captioning is not.
- Updates the desktop to Tauri 2.13 and the dialog plugin to 2.9.0. Linux GTK dependencies now select glib 0.22.11 instead of the version affected by GHSA-wrw7-89jp-8q8g. macOS and Windows use their native desktop stacks.

[Release notes](docs/releases/RELEASE_NOTES_v15.1.0.md).

# [v15.0.2 - Native Runtime, Living Studio] (2026-11-30)

- Updated the Tauri desktop dependency `serde_with` from `3.17.0` to `3.25.0` in `src-tauri`. ([PR #87](https://github.com/TaeSooPark-PTS/LatticeAI/pull/87))

[Release notes](docs/releases/RELEASE_NOTES_v15.0.2.md).

# [v15.0.1 - Native Runtime, Living Studio] (2026-11-30)

- Hugging Face downloads require commit pins by default, verify SHA-256 digests where available, and retain offline loading of cached models.
- Local inference requests accept HTTP and HTTPS URLs only, including redirects. Bandit no longer reports B615 or B310 in the Python worker.
- Added a one-page developer guide in English and Korean and simplified both READMEs.

[Release notes](docs/releases/RELEASE_NOTES_v15.0.1.md).

# [v15.0.0 - Native Runtime, Living Studio] (2026-11-29)

- Added the 10th Rust crate `lattice-render` (native `.docx`/`.xlsx`/`.pptx`/PDF output), native PDF text extraction (`360.68x` speedup), 4 Tree-sitter AST chunkers, direct `llm_http`/`embed_http` transport, SQLite `cloud_budget_ledger`, and Zero-Worker Supervisor mode.
- Upgraded `lattice-retrieval` to SIMD `LATHNSW1` vector persistence, Leiden community detection, Global GraphRAG (`/api/brain/communities`, `/api/search/global`), and server-computed 3D graph layout (`dim=3d`) paired with `CommunitiesPanel.tsx`, `?node=` deep links, `730`-day Chronicle timelines, and rAF chat coalescing.
- Shipped SQLite `durable_workflow_runs`, `MultiAgentRunner` (5-role Blackboard + 25 native tools), outbound stdio/HTTP MCP client (`/mcp/servers/{id}/{discover,call}`), SSE workflow streaming, `/api/realtime/ws` replay, SQLite `audit_events` SIEM export, ReactFlow DAG Studio + `StepInspectorDrawer` + linear-space Myers diff, Python worker slimdown (`20 -> 16` routes), native `ltcai` CLI, Tauri 2.11 tray/shortcuts/deeplinks, and updated VS Code & Browser extensions (`451` paths / `496` operations).

[Release notes](docs/releases/RELEASE_NOTES_v15.0.0.md).

# [v14.9.0 - Native Paths, Inspectable Runs] (2026-11-29)

- Migrated vector HNSW hot paths (`lattice-retrieval`), rule extraction (`lattice-core::extract`), HTML/OOXML parsing (`lattice-ingest::parse`), and 2D force-directed graph layout (`graph_layout.rs`) natively into Rust (`22.78x` faster 10k-vector p50, `300/300` extract parity, `3.27x` 1,000-file ingest, `0.285 ms` 500-node cached layout p50).
- Shipped the durable Workflow Run Inspector (`RunInspector.tsx`, `StepTimeline.tsx`, `lattice.workflow.trace.v2` trace export, 3 manual step retries with `manual_retries_remaining`) and Saved Searches / Smart Collections (`collections_api`, `SavedCollections.tsx`, `SaveSearchButton.tsx`, `CommandPalette.tsx`).
- Defaulted archive import to `merge` with verified preview + confirmation for `replace`, bounded runtime cloud token reservations/SSE/restore paths, wired shared `CloudBudgetMeter` + folder watch pause/resume timeline events, and enforced exact `14.9.0` release artifact validation and signing.

[Release notes](docs/releases/RELEASE_NOTES_v14.9.0.md).

# [v14.8.0 - Safe Restore, Reliable Runs] (2026-11-29)

- Encrypted archive merge preserves existing attachments and adds imported files after validating any name collisions.
- Workflow conditions evaluate run inputs and completed step outputs. Approval resumes the gated step and preserves prior results.
- Workspace switches cancel pending conversation loads and discard stale responses.
- Hub model loading honors the selected revision and verifies configured SHA-256 digests for cached assets. Managed downloads record their completed commit.
- Archive imports invalidate native HNSW caches so restored vectors can be found immediately.
- The activity panel resolves the backend origin before opening its server-sent event stream.

[Release notes](docs/releases/RELEASE_NOTES_v14.8.0.md).

# [v14.7.0 - Private Scope, Verified Index] (2026-11-28)

Added per-owner `private` documents and notes inside workspaces across `lattice-core`, `lattice-retrieval`, `lattice-ingest`, `lattice-platform`, and Brain ingestion UI/API with owner-scoped node/concept IDs and cross-surface isolation; flipped `LATTICEAI_VECTOR_INDEX` default to `hnsw` after verifying recall@10 on `datasets/rag_eval_v1.json` (`baseline=1.0000`, 5 churn rounds `[0.9990625, 0.9984375, 0.9978125, 0.99625, 0.9965625]`); completed Hugging Face revision pinning and SHA-256/LFS digest verification; upgraded small-model multi-source synthesis (`synthesis.rs`) with structured `[S1]`..`[Sn]` scaffolding and fail-closed `NEEDS_REVIEW` coverage verification; added opt-in `LATTICEAI_SELF_MODEL_LLM_REFINER` proposal refinement and `desk::open_keys_in` snoozed-suppression regression test; and shipped the Brain Network share UI panel inside `BrainGovernanceHub`.

See [docs/releases/RELEASE_NOTES_v14.7.0.md](docs/releases/RELEASE_NOTES_v14.7.0.md).

# [v14.6.0 - Within Your Scope] (2026-11-28)

`brain_event` automations are now owner-scoped by default (`owner_scope: "self"`). A `"workspace"` scope fires on shared items owned by others, never on private or conversation items, and never across workspaces. Existing multi-user triggers that watched colleagues' uploads must be set to the **Workspace** scope; single-user installs are unaffected. New `source_types` and `title_contains` filters ship with a UI form. Fixed: dismissed or approved synthesis proposals no longer stay `pending` and block re-proposals (stale `effective_status`). Hugging Face revision pinning is now applied on download and load paths (`LATTICEAI_HF_REVISIONS` overrides); silent `TypeError` retries that dropped endpoint, token, or revision were removed. Models already downloaded are not re-pinned, and unpinned repositories still use `main`. The hooks catalog reports honest `executed`, `implementation`, and `not_executed_reason` fields.

See [docs/releases/RELEASE_NOTES_v14.6.0.md](docs/releases/RELEASE_NOTES_v14.6.0.md).

# [v14.5.0 - Living Automations] (2026-11-27)

Shipped live scheduled (`interval`) and event-driven (`brain_event`) automations backed by `workflow_designer/triggers/`, `GraphWriter` post-ingest dispatch, Review Center draft staging, and real `armed` rows on `GET /workflows/api/triggers`; added provenance/trust-aware "latest" ranking and active citation feedback demotion/boost in `lattice-core` and `lattice-retrieval`; added `POST /api/portability/vault` Markdown/Obsidian ZIP export with Settings UI (`431` paths / `474` operations); and added Capture Import Sources UI (Obsidian/Notion/Git/Mail), searchable Conversation Library with Markdown export, workflow run history/replay, export/stop fixes, bulk review actions, search filters, and one-click "not a good source" feedback.

See [docs/releases/RELEASE_NOTES_v14.5.0.md](docs/releases/RELEASE_NOTES_v14.5.0.md).

# [v14.4.0 - Measured Retrieval] (2026-11-27)

First release measured with the real EmbeddingGemma 2 and `BAAI/bge-reranker-v2-m3` weights. Fixed "latest" questions losing the answer to recency sort, workspace scope applied before the top-k cut, reranker warm-up at worker start, and once-only loading of the embedding model on concurrent cold requests; `pip install "ltcai[rag]"` now installs `torchvision`; re-measured and raised the v14.3.0 hash gates (previously measured with the vector lane inactive); and the 3D Living Brain label, WebGL context loss and hover picking updates.

See [docs/releases/RELEASE_NOTES_v14.4.0.md](docs/releases/RELEASE_NOTES_v14.4.0.md).

# [v14.3.0 - Temporal Synthesis] (2026-11-27)

Fixed post-send desktop chat collapse, `Cmd/Ctrl+K` "Today's briefing" cross-route opening, 2D Memory Graph "Show superseded" filtering, and command palette keyboard scrolling; upgraded chat retrieval with IDF/BM25F relevance ranking, true `as_of` valid-time evaluation and year-only parsing, stricter Self-RAG coverage abstention, and CI chat-path ratchet floors (`R@5 0.9194 → >=0.98`, `MRR 0.6122 → >=0.85`, `nDCG@10 0.6826 → >=0.87`, `temporal_ordering` `R@5 0.600 → >=0.99`, `MRR 0.267 → >=0.79`); and hardened multi-user privacy and integrity across share bundle export/import, scoped temporal prefilters, scope-before-`LIMIT` graph/brain/search queries, fail-closed Chronicle viewer filtering, and indexed supersede-on-ingest identity lookups.

See [docs/releases/RELEASE_NOTES_v14.3.0.md](docs/releases/RELEASE_NOTES_v14.3.0.md).

# [v14.2.0 - Temporal Synthesis] (2026-11-27)

Rebuilt retrieval around time: token, AST and parent-child chunking with contextual prefixes; EmbeddingGemma 2 through the new `auto` embedding default and optional `rag` extra; cross-encoder reranking with RRF fallback; two-stage temporal ranking with `sort_by`, time-intent prefilters and `SUPERSEDES` handling; history-aware query rewrite, MMR and a Self-RAG gate in chat; a 3D living brain view, fixed-viewport desktop shell and command palette; the `ltcai search` CLI; and fixes for a multi-user conversation leak, upload and folder ownership, and shared-bundle import. Real EmbeddingGemma 2 and reranker model loading was not verified in the build environment.

See [docs/releases/RELEASE_NOTES_v14.2.0.md](docs/releases/RELEASE_NOTES_v14.2.0.md).

# [v14.1.2 - Living Synthesis] (2026-11-25)

Enforced a repository-wide zero-comments standard across every tracked source language: stripped all human-written inline comments, block comments, docstrings, JSDoc, and suppression directives while preserving only machine-parsed shebangs and `/// <reference ... />` directives; resolved every surfaced Ruff, mypy, TypeScript, and Rust Clippy issue directly in source code without weakening any global lint or type-check configuration; wired `npm run check:no-comments` (`scripts/check_no_comments.mjs`) into `npm run lint` and `.github/workflows/ci.yml`; and documented the permanent no-comments policy in `AGENTS.md`, `CONTRIBUTING.md`, and Korean mirrors.

See [docs/releases/RELEASE_NOTES_v14.1.2.md](docs/releases/RELEASE_NOTES_v14.1.2.md).

# [v14.1.1 - Living Synthesis] (2026-11-25)

Completed the zero-technical-debt pass across Python formatting, McCabe complexity, server i18n ratcheting, and container hygiene: formatted all 219 Python files with `ruff format .` in a dedicated commit (`55ba57c381a433066fd94434c3a6250c4a1beb59`) recorded in `.git-blame-ignore-revs` and enforced `ruff format --check .` in `npm run lint:python` / CI; decomposed `create_models_router` and `create_worker_compute_router`, removed all remaining `"C901"` per-file ignores in `pyproject.toml` (`max-complexity = 20` enforced globally with zero exemptions), and split `/worker/extract` tests into `tests/unit/test_worker_compute_extract.py`; closed `scripts/check_server_i18n.mjs` to `0 unclaimed` modules by explicitly registering `worker_compute_render.py` and `worker_resilience.py` in `NON_ROUTER_HELPERS` and failing closed on any future unclassified `latticeai/api/*.py` module; and added explicit `--chown=lattice:lattice --chmod=0755` to the `lattice-host` runtime copy in `Dockerfile`.

See [docs/releases/RELEASE_NOTES_v14.1.1.md](docs/releases/RELEASE_NOTES_v14.1.1.md).

# [v14.1.0 - Living Synthesis] (2026-11-25)

Resolved critical v14.0.0 regressions and hardened full-stack static analysis and documentation: unified Rust ↔ Python timestamps onto offset-free UTC (`YYYY-MM-DDTHH:MM:SS`) with multi-timezone regression tests; pinned production Tauri builds strictly to port `4825` via `PortPolicy::PinnedProduction` with fail-fast diagnostics; narrowed all broad Python `except Exception` catches, enabled Ruff `"BLE"`, lowered McCabe `max-complexity` to `20`, and minimized Bandit ignores; introduced `rust/lattice-auth/src/messages.rs` + `CsrfReason` and direct `BackendStatus` returns for infallible Tauri commands; enabled TypeScript 7 `"noUncheckedIndexedAccess": true` across 68 frontend files (457 errors fixed at 100% Vitest coverage across 113 files / 1,852 tests); expanded Playwright `visual` smoke CI to run on pull requests as well as `main`; and refreshed all repository Markdown docs and Korean mirrors to `v14.1.0`.

See [docs/releases/RELEASE_NOTES_v14.1.0.md](docs/releases/RELEASE_NOTES_v14.1.0.md).

# [v14.0.0 - Living Synthesis] (2026-11-25)

Delivered full-stack security, concurrency, desktop/extension, and CI/CD hardening: versioned `$scrypt$` `Result`-based hashing, bounded rate limiting with unified HTTP `429` + `Retry-After` and English CSRF denials in `lattice-auth`; pure-Rust UTC clock eliminating all `unsafe` `libc` calls in `lattice-core`; non-blocking `spawn_blocking` filesystem/session I/O, bounded HNSW/cloud-budget caches, fail-closed proxy client, and `EnvOverlayProbe` across Rust crates; platform-guarded MLX extras, `ContextVar` LLM router DI, and re-enabled Ruff security rules in Python; strict TypeScript 7 compiler flags and modular `AppRouteView.tsx` at 100% Vitest coverage; serialized Tauri gateway lifecycle with pinned `127.0.0.1:4825` CSP/capabilities; hardened VS Code and browser extensions; real `windows-latest` Rust CI, `macos-latest` Tauri CI, and digest-pinned multi-stage Docker smoke CI; and modernized `14.0.0` architecture documentation.

See [docs/releases/RELEASE_NOTES_v14.0.0.md](docs/releases/RELEASE_NOTES_v14.0.0.md).

# [v13.9.0 - Living Synthesis] (2026-11-24)

Resolved all six PR #69 security and integrity findings (strict workspace-scoped integrity repairs with admin-gated global mode, shared `Store` single-writer routing for all Brain mutations, workspace ownership verification for every node/edge/correction/merge target, Windows handle-pinned component-by-component TOCTOU-safe I/O, claim-level grounding & fabricated-citation penalties in real-model RAG eval, and posture-gating `/host/diagnostics`), folded all 16 Brain extension endpoints into canonical `brain_api::MOUNTED` and `memory_brain.json` with regenerated `frontend/src/api/openapi.ts`, shipped five dedicated interactive React Brain Governance UI panels with Vitest tests, and added `.github/workflows/nightly-rag-eval.yml`.

See [docs/releases/RELEASE_NOTES_v13.9.0.md](docs/releases/RELEASE_NOTES_v13.9.0.md).

# [v13.8.0 - Living Synthesis] (2026-11-24)

Delivered the complete Digital Brain Platform hardening roadmap (P0–P3): authentic RAG evaluation separating deterministic fixtures from live local/cloud models with a versioned 320-query dataset (`datasets/rag_eval_v1.json`), unified KG integrity checker with dry-run blast-radius previews, auto-backup, and fault-injection tests, homonym-safe fuzzy Entity Resolution with persistent audit trail and selective rollback, OS-level fd-confined `O_NOFOLLOW` TOCTOU-safe sandbox & PII/secret-redacted cloud egress, Embedding Model Registry with shadow re-indexing/cutover/rollback, least-privilege 5-role Multi-Agent orchestrator, Knowledge Learning Loop, incremental watch move/pause delivery, `Origin Country → Vendor → Execution` Model Library UX, desktop health-watchdog + redacted `/host/diagnostics`, topic clustering, knowledge gap detection, `Modality::Video`, audit retention pruning, and offboarding revocation receipts.

See [docs/releases/RELEASE_NOTES_v13.8.0.md](docs/releases/RELEASE_NOTES_v13.8.0.md).

# [v13.7.2 - Living Synthesis] (2026-11-24)

Migrated all Rust workspace callers (`lattice-host`, `lattice-chat`, `lattice-platform`, `lattice-agent`, `lattice-retrieval`, `src-tauri`, and all integration tests) to canonical domain module paths (`lattice_platform::<domain>::*`, `lattice_agent::<group>::*`), removed the obsolete flat crate-root `pub use` compatibility maps from `lattice-agent` and `lattice-platform`, and removed the last unused `lattice_chat::crate_ready()` scaffold stub.

See [docs/releases/RELEASE_NOTES_v13.7.2.md](docs/releases/RELEASE_NOTES_v13.7.2.md).

# [v13.7.1 - Living Synthesis] (2026-11-24)

Purged all remaining legacy `forward()` fallbacks and dead compatibility scaffolding in `lattice-ingest`, `lattice-platform`, and `lattice-retrieval` (returning HTTP `503` consistently when `GraphWriter` is unwired), added native `source: "git"` and unwired-`GraphWriter` 503 integration tests in `local_files_replay.rs`, and pruned pre-`13.7.0` review/plan/legacy docs while preserving all benchmark documents.

See [docs/releases/RELEASE_NOTES_v13.7.1.md](docs/releases/RELEASE_NOTES_v13.7.1.md).

# [v13.7.0 - Living Synthesis] (2026-11-24)

Implemented native Rust `GraphWriter` Obsidian vault (`[[wikilink]]` `LINKS_TO` edges) and Notion/Git/Mail interop bridges in `lattice-ingest`, migrated Vite 8 and Vitest 5 configs to native ESM `.mts`, pruned pre-`v13.0.0` release notes (`v13.0.0+` floor), and modernized `ARCHITECTURE.md` and `docs/ko/ARCHITECTURE.md` to `13.7.0`.

See [docs/releases/RELEASE_NOTES_v13.7.0.md](docs/releases/RELEASE_NOTES_v13.7.0.md).

# [v13.6.0 - Living Synthesis] (2026-11-24)

Eliminated the last TypeScript 5 dependency (`openapi-typescript@7.13.0`, `openapi-ts5` alias, `scripts/run_openapi_typescript.mjs`, and `overrides`) by introducing a zero-dependency native TypeScript 7 (`tsgo`) OpenAPI declaration generator (`scripts/generate_openapi_types.mjs`), and split the five monolithic `tests/unit/test_cov_p1b_remaining*.py` coverage bundles into nine domain-focused unit test modules backed by `tests/unit/_runtime_test_fakes.py`.

See [docs/releases/RELEASE_NOTES_v13.6.0.md](docs/releases/RELEASE_NOTES_v13.6.0.md).

# [v13.5.0 - Living Synthesis] (2026-11-24)

Delivered one-click cross-platform engine installation and **Qwen3.8 27B 4-bit** setup across macOS (`omlx` Homebrew + zero-Homebrew universal2 wheel fallback, `local_mlx`), Windows (`winget` Ollama / llama.cpp / LM Studio + `pip` fallback), and Linux (Ollama install script + `pip` / `vllm`) with real-time available-RAM pressure tuning, upgraded the workspace typechecker to **TypeScript 7.0.2 (`tsgo`)** and `scripts/check_i18n_literals.mjs` to `@babel/parser`, and refactored `engine_adapters.py` and `model_loading.py` while removing dead code and obsolete tests.

See [docs/releases/RELEASE_NOTES_v13.5.0.md](docs/releases/RELEASE_NOTES_v13.5.0.md).

# [v13.4.2 - Living Synthesis] (2026-11-24)

Added first-class **oMLX (`jundot/omlx`)** engine integration with hardware-tuned tiered RAM/SSD KV caching and elevated **`mlx-community/Qwen3.8-27B-4bit`** to recommended and downloadable status on 32GB+ Apple Silicon Macs.

See [docs/releases/RELEASE_NOTES_v13.4.2.md](docs/releases/RELEASE_NOTES_v13.4.2.md).

# [v13.4.1 - Living Synthesis] (2026-11-23)

Resolved major/breaking dependency upgrades across frontend (`typescript@7.0.2`, `vitest@5.1.1`, `jsdom@31`, `@testing-library/jest-dom@8`), Rust workspace (`axum@0.8`, `rusqlite@0.43`, `sha2@0.11`, `scrypt@0.12`, `fancy-regex@0.20`, `zip@9`, `reqwest@0.13`, `ed25519-dalek@3`, `notify@8`), and Tauri desktop (`tauri@2.11.6`, `plist@1.8.0`, `time@0.3.55`), maintaining 100% Vitest coverage and full workspace compilation.

See [docs/releases/RELEASE_NOTES_v13.4.1.md](docs/releases/RELEASE_NOTES_v13.4.1.md).

# [v13.4.0 - Living Synthesis] (2026-11-20)

Delivered the model-agnostic Universal Adaptive Agent Harness (`probe.rs` 3-turn micro-probing, observation-first tool ranking & bilingual domain classification, deterministic UI bounding-box center resolution `ui_resolve.rs`, malformed-JSON repair & ChatML completion prefill, active vs. superseded evidence separation `rag_grounding.rs`), modular native web fetching & Computer Use bridge parity, a reproducible 25-task live empirical benchmark on `Qwen2.5-0.5B-Instruct-Q4_K_M` lifting overall task pass rate from `28.0%` raw (`24.0%` standard loop) to `84.0%` (`+56.0 pp` / `+200.0%` relative gain, `100.0%` Computer Use, `100.0%` RAG Grounding, `-63.3%` latency), and 100% EN <-> KO bidirectional GitHub Markdown parity.

See [docs/releases/RELEASE_NOTES_v13.4.0.md](docs/releases/RELEASE_NOTES_v13.4.0.md) and [docs/ADAPTIVE_HARNESS_BENCHMARK.md](docs/ADAPTIVE_HARNESS_BENCHMARK.md).

# [v13.3.1 - Living Synthesis] (2026-11-19)

Delivered two-phase async incremental chunk synchronization for semantic embedding contracts (`plan_incremental_sync` + async `/worker/embed` + `commit_incremental_sync`, `watch_deliver.rs`), wired `AnswerProof.tsx` claim verification telemetry (`claim_verification`) and `BrainIntelligencePanel.tsx` entity resolution & temporal timeline summary cards (full Korean/English i18n at 100% Vitest coverage), and enabled weekly full-stack `.github/dependabot.yml` dependency monitoring.

See [docs/releases/RELEASE_NOTES_v13.3.1.md](docs/releases/RELEASE_NOTES_v13.3.1.md).

# [v13.3.0 - Living Synthesis] (2026-11-19)

Wired core v13.2.0 subsystems (`post_idempotent_compute`, `verify_grounding_and_abstention`, `entity_resolution` & `temporal`, `DebouncedWatchEngine` & `sync_document_incremental`, `DurableWorkflowStore`) into live HTTP, chat, watch, and workflow execution paths; fixed `worker_resilience.py` concurrency, cancellation, and streaming timeout bugs as well as `ingest.rs` temporary-file collisions and silent structure-overlay failures; achieved zero non-test `.unwrap()` calls across the Rust workspace, consolidated 7 duplicated `unsafe libc` local-time blocks into `clock.rs`, and eliminated every handwritten production file over 800 lines across the stack (maintaining 100% Vitest coverage).

See [docs/releases/RELEASE_NOTES_v13.3.0.md](docs/releases/RELEASE_NOTES_v13.3.0.md).

# [v13.2.1 - Living Synthesis] (2026-11-19)

Completed full-stack modularization refactoring across the Rust workspace (`lattice-auth`, `lattice-core`, `lattice-ingest`, `lattice-retrieval`, `lattice-agent`, `lattice-platform`, `lattice-host`), Python (`model_capability_registry.py`, `worker_compute.py`), and Frontend (`brainData.ts`); removed unreferenced dead code and retired legacy orbital Brain layers across the stack (maintaining 100% Vitest coverage); and hardened Ubuntu `t64` visual-regression CI mirror failover.

See [docs/releases/RELEASE_NOTES_v13.2.1.md](docs/releases/RELEASE_NOTES_v13.2.1.md).

# [v13.2.0 - Living Synthesis] (2026-11-19)

Delivered bi-temporal Knowledge Graph point-in-time queries and non-destructive Korean/English entity resolution (`temporal.rs`, `entity_resolution.rs`), claim-level grounding verification and abstention (`grounding.rs`) with separated model-agnostic RAG evaluation (`rag_eval_grounded.rs`), OS-event debounced watching, chunk-level incremental re-embedding, and table/page/OCR structure-preserving ingestion (`incremental_watch.rs`, `incremental_sync.rs`, `document_structure.rs`), a durable DAG agent workflow engine with atomic checkpoints, SHA-256 idempotency ledger, approval-across-restart recovery, and rollback (`kernel/workflow.rs`), plus worker idempotent retry and timeout isolation (`worker.rs`, `worker_resilience.py`), cloud secret-file blocking (`boundary.rs`), honest graph status probes (`onedoor.rs`, `audit.rs`), and the Section 16 end-to-end product verification suite (`roadmap_section16_suite.rs`, 16.1–16.4).

See [docs/releases/RELEASE_NOTES_v13.2.0.md](docs/releases/RELEASE_NOTES_v13.2.0.md).

# [v13.1.0 - Living Synthesis] (2026-11-18)

Added the interactive Knowledge Graph node inspector, single-query 2-Hop neighborhood reasoning synthesis (`neighborhood_synthesis.rs`, `GraphNodeInspector.tsx`, `MultiHopSynthesisView.tsx`), conflict filtering and one-click contradiction staging/resolution (`ContradictionInspector.tsx`), one-click **Save to Brain** chat promotion, inline staged change-proposal diff approval/rejection (`InlineStagedProposals.tsx`), live active-tool step indicators, source-modal graph jumps (`AnswerProof.tsx`), embedding backlog progress bars with **Index now** drain (`POST /api/index/drain`) and `stale_embedder` preservation (`health.rs`), model download byte/filename progress and cooperative cancellation (`InstallScreen.tsx`, `ModelsPanel.tsx`), `⌘K` knowledge-node focus, reactive workspace cache invalidation, and zero-leak Korean/English localization (100% Vitest coverage).

See [docs/releases/RELEASE_NOTES_v13.1.0.md](docs/releases/RELEASE_NOTES_v13.1.0.md).

# [v13.0.0 - Sovereign Synthesis] (2026-11-18)

Enforced cross-domain decoupling (`lattice_core::redact`, `lattice_agent::seam::worker`, `modelops` → `http_reply`, `domain_boundaries.rs`) and unified Rust server i18n (`lattice-auth` → `lattice_core::messages`, 146 catalog messages verified by `check_server_i18n.mjs`), added 2-Hop Knowledge Graph reasoning chains, bridge concepts, and contradiction synthesis (`reasoning_paths.rs`, `MultiHopSynthesisView.tsx`), introduced single-transaction review store mutations, one-click reversible folder reorganization undo (`reversible_reorganization.rs`, `ReviewCard.tsx`), and durable conversation document sessions (`chat_document_sessions.json`), and modularized frontend API modules (`streaming.ts`, `transfers.ts`, 100% Vitest) and the Tauri backend.

See [docs/releases/RELEASE_NOTES_v13.0.0.md](docs/releases/RELEASE_NOTES_v13.0.0.md).

---

# Release Notes

This repository keeps public release history from **13.0.0 through 16.2.0** (the modern Rust-host + domain-grouped architecture era). `SECURITY.md` supports the `16.x`, `15.x`, `14.x`, and `13.x` eras, and this index follows the same boundary.

## Releases (13.0.0+)

- [v16.2.0 - Trusted Local Workspace](docs/releases/RELEASE_NOTES_v16.2.0.md)
- [v16.1.3 - Trusted Local Workspace](docs/releases/RELEASE_NOTES_v16.1.3.md)
- [v16.1.2 - Trusted Local Workspace](docs/releases/RELEASE_NOTES_v16.1.2.md)
- [v16.1.1 - Trusted Local Workspace](docs/releases/RELEASE_NOTES_v16.1.1.md)
- [v16.1.0 - Trusted Local Workspace](docs/releases/RELEASE_NOTES_v16.1.0.md)
- [v16.0.0 - Spatial Intelligence Studio](docs/releases/RELEASE_NOTES_v16.0.0.md)
- [v15.9.0 - Lean 28-Crate Core & Native Engine](docs/releases/RELEASE_NOTES_v15.9.0.md)
- [v15.8.0 - Verified Runtime & Studio](docs/releases/RELEASE_NOTES_v15.8.0.md)
- [v15.7.0 - Verified Runtime & Studio](docs/releases/RELEASE_NOTES_v15.7.0.md)
- [v15.6.0 - Complete Local Studio](docs/releases/RELEASE_NOTES_v15.6.0.md)
- [v15.5.0 - Peak Local Engine](docs/releases/RELEASE_NOTES_v15.5.0.md)
- [v15.4.0 - Teach by Example](docs/releases/RELEASE_NOTES_v15.4.0.md)
- [v15.3.1 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.3.1.md)
- [v15.3.0 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.3.0.md)
- [v15.2.1 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.2.1.md)
- [v15.2.0 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.2.0.md)
- [v15.1.0 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.1.0.md)
- [v15.0.2 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.0.2.md)
- [v15.0.1 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.0.1.md)
- [v15.0.0 - Native Runtime, Living Studio](docs/releases/RELEASE_NOTES_v15.0.0.md)
- [v14.9.0 - Native Paths, Inspectable Runs](docs/releases/RELEASE_NOTES_v14.9.0.md)
- [v14.8.0 - Safe Restore, Reliable Runs](docs/releases/RELEASE_NOTES_v14.8.0.md)

- [v14.4.0 - Measured Retrieval](docs/releases/RELEASE_NOTES_v14.4.0.md)
- [v14.3.0 - Temporal Synthesis](docs/releases/RELEASE_NOTES_v14.3.0.md)
- [v14.2.0 - Temporal Synthesis](docs/releases/RELEASE_NOTES_v14.2.0.md)
- [v14.1.2 - Living Synthesis](docs/releases/RELEASE_NOTES_v14.1.2.md)
- [v14.1.1 - Living Synthesis](docs/releases/RELEASE_NOTES_v14.1.1.md)
- [v14.1.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v14.1.0.md)
- [v14.0.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v14.0.0.md)
- [v13.9.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.9.0.md)
- [v13.8.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.8.0.md)
- [v13.7.2 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.7.2.md)
- [v13.7.1 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.7.1.md)
- [v13.7.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.7.0.md)
- [v13.6.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.6.0.md)
- [v13.5.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.5.0.md)
- [v13.4.2 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.4.2.md)
- [v13.4.1 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.4.1.md)
- [v13.4.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.4.0.md)
- [v13.3.1 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.3.1.md)
- [v13.3.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.3.0.md)
- [v13.2.1 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.2.1.md)
- [v13.2.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.2.0.md)
- [v13.1.0 - Living Synthesis](docs/releases/RELEASE_NOTES_v13.1.0.md)
- [v13.0.0 - Sovereign Synthesis](docs/releases/RELEASE_NOTES_v13.0.0.md)

## Canonical History

The canonical per-release history is maintained in:

- [RELEASE.md](RELEASE.md)
- [docs/CHANGELOG.md](docs/CHANGELOG.md)
