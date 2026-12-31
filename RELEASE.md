[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./docs/ko/RELEASE.md)

# Lattice AI Release Guide

This document is the single checklist and canonical release ledger for building, verifying, and publishing Lattice AI across `npm`, `PyPI`, `VS Code Marketplace`, `Cursor`, `Antigravity`, `Open VSX`, macOS Apple Silicon DMG, and Windows x64 NSIS/MSI installer releases.

> **CI-gated automatic Release → CD (`.github/workflows/release.yml` → `.github/workflows/publish.yml`)**:
> `main` is PR-gated with every core CI check required and the branch up to date. Full CI runs on PRs and manual dispatch, not every `main` push. A `main` push starts `release.yml`, which verifies the merged PR's full green CI and identical tree, checks version consistency and bilingual release docs, tags and builds exact-version assets (core packages, macOS Apple Silicon DMG, and Windows x64 NSIS/MSI installers), then chains `publish.yml` for npm, PyPI, Marketplace, and Open VSX. CD verifies the tagged tree independently. Automatic releases skip `[skip release]` / `[no release]` and already-published versions. Tag pushes and manual runs still require a verified PR or a dispatched full CI run on the exact `main` commit.

Release runs `cargo xtask bump-version --check` before building. Both Release and CD invoke the dependency audit for the exact verified commit. Failed or cancelled audits block tag creation, GitHub Release, asset attachment and registry publication. Manual runs require the same checks. Preserve the evidence of an existing tag when testing a different tree locally.

> **Exact-version artifact publishing only (never use wildcards)**:
> Manual fallback commands must always name exact-version files:
> - PyPI: `twine upload dist/ltcai-X.Y.Z-py3-none-any.whl dist/ltcai-X.Y.Z.tar.gz`
> - npm: `npm publish ltcai-X.Y.Z.tgz`
> - VS Code Marketplace: `vsce publish --packagePath dist/ltcai-X.Y.Z.vsix`
> - Open VSX: `ovsx publish dist/ltcai-X.Y.Z.vsix`
> - macOS DMG: `src-tauri/target/release/bundle/dmg/Lattice AI_X.Y.Z_aarch64.dmg`
> - Windows NSIS: `src-tauri/target/release/bundle/nsis/Lattice AI_X.Y.Z_x64-setup.exe`
> - Windows MSI: `src-tauri/target/release/bundle/msi/Lattice AI_X.Y.Z_x64_en-US.msi`

> **Release evidence retention policy (`output/release/`)**: Versioned screenshot and walkthrough GIF evidence is kept for the latest 3 releases only. `npm run release:evidence` automatically runs `scripts/prune_release_evidence.mjs` after capture (`LTCAI_RELEASE_EVIDENCE_KEEP` configures retention), and historical evidence can be regenerated at any time by checking out the corresponding git tag.

## Windows signing and dependency evidence

Provision the release job with the secrets `WINDOWS_PFX_BASE64` and `WINDOWS_PFX_PASSWORD` and the independently configured variables `WINDOWS_PUBLISHER` (exact certificate subject) and `WINDOWS_CERT_SHA256` (64 hex digits). Use an isolated runner with PowerShell 7.4 or newer and the x64 Windows SDK. Rotate the certificate and pin together before the last 30 days of validity. When signing is enabled, missing or mismatched credentials block publication. If none of the four signing settings is configured, the existing workflow builds unsigned NSIS/MSI installers and emits a warning; do not describe those artifacts as Authenticode-signed.

The Windows job builds without bundling, signs the application, bundles the signed executable and verifies both signed installers before staging hashes. SignTool and Authenticode check the trust chain, timestamp and pinned publisher. The temporary PFX and imported keys are cleaned up on exit. Before promotion, exercise install, upgrade and removal for both formats on clean VMs with a disposable user profile and compare its data before and after removal.

Dependency Audit publishes CycloneDX inventories for the Cargo lockfiles of the host, the desktop app and the packs and for the VS Code package lock alongside Python and npm. The Rust inventories include every locked package, including optional and development dependencies. Match the artifact name to the commit and run ID and verify `sbom-checksums.txt` before comparing inventories.

## v16.2.0 — Trusted Local Workspace (2026-12-31)

Lattice AI 16.2.0 focuses on a low-maintenance local model runtime experience: automatic read-only local model discovery (managed store, Hugging Face cache, LM Studio, Ollama API, custom watch folders, and strictly opt-in `~/Downloads`), budget-driven multi-model residency with LRU auto-eviction and serialized load/unload transitions, a refreshed Local Models Hub UI with per-model memory shares, hardened read-only external model allowlists across the MLX worker and OS sandboxes, and opt-in Anthropic Resumable Messages Beta support for long-running tasks. The Brain store remains at format 5. Back up the complete data directory before upgrading.

```text
dist/ltcai-16.2.0-py3-none-any.whl
dist/ltcai-16.2.0.tar.gz
dist/ltcai-16.2.0.vsix
ltcai-16.2.0.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_16.2.0_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_16.2.0_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_16.2.0_x64_en-US.msi
```

[Release notes](docs/releases/RELEASE_NOTES_v16.2.0.md).

## v16.1.3 — Trusted Local Workspace (2026-12-30)

Lattice AI 16.1.3 hardens sandbox network isolation and desktop execution paths, tightens backend and worker error handling, reduces GitHub Actions release cache pressure, and adds opt-in CRAG web search fallback and opt-in local LLM query rewriting for low-recall turns. The Brain store remains at format 5. Back up the complete data directory before upgrading.

```text
dist/ltcai-16.1.3-py3-none-any.whl
dist/ltcai-16.1.3.tar.gz
dist/ltcai-16.1.3.vsix
ltcai-16.1.3.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_16.1.3_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_16.1.3_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_16.1.3_x64_en-US.msi
```

[Release notes](docs/releases/RELEASE_NOTES_v16.1.3.md).

## v16.1.2 — Trusted Local Workspace (2026-12-29)

Lattice AI 16.1.2 hardens the local workspace and improves memory use. Workspace state is read and written in individual SQLite records; review counts reuse a single snapshot and search avoids redundant scoring buffers. File proposals check exact base content and workspace ownership, cloud requests cannot override the saved local-only policy, and interrupted restores retain recovery material. Korean keyword analysis, model lifecycle, chat context limits, and desktop input and tray behavior are improved. The Brain store remains at format 5. Back up the complete data directory before upgrading.

The Linux desktop single-instance plugin now resolves `zbus` and `zbus_macros` 5.19.1 rather than 5.19.0, addressing RUSTSEC-2026-0724. Native Linux desktop and vault paths already use patched `zbus` 6.9.0. Both paths remain enabled.

```text
dist/ltcai-16.1.2-py3-none-any.whl
dist/ltcai-16.1.2.tar.gz
dist/ltcai-16.1.2.vsix
ltcai-16.1.2.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_16.1.2_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_16.1.2_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_16.1.2_x64_en-US.msi
```

[Release notes](docs/releases/RELEASE_NOTES_v16.1.2.md).

## v16.1.1 — Trusted Local Workspace (2026-12-27)

Lattice AI 16.1.1 is a security release of the **Trusted Local Workspace** line. It moves the libraries for signatures, JSON and fonts to versions without known vulnerabilities. It also keeps the records of several accounts on one computer apart. Device keys, signatures and stored data stay valid, and the Brain store stays on `KG_DB_FORMAT_VERSION = 5`. Everything of 16.1.0 is still in the app; see its [release notes](docs/releases/RELEASE_NOTES_v16.1.0.md). Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

```text
dist/ltcai-16.1.1-py3-none-any.whl
dist/ltcai-16.1.1.tar.gz
dist/ltcai-16.1.1.vsix
ltcai-16.1.1.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_16.1.1_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_16.1.1_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_16.1.1_x64_en-US.msi
```

[Release notes](docs/releases/RELEASE_NOTES_v16.1.1.md).

## v16.1.0 — Trusted Local Workspace (2026-12-27)

Lattice AI 16.1.0, **Trusted Local Workspace**, makes what the app stores, runs and sends easier to check. Agent runs can be taken back and each changing step is proven in the audit chain. The Library lists 47 signed packs that run in a sandbox on macOS and Linux. Voice conversations and meeting notes run on the computer. A decision ledger, questions about a past day and what-if branches keep the evidence as it was. The data folder can be encrypted and two of your own computers can be paired. The Brain store moves to `KG_DB_FORMAT_VERSION = 5`: an older store is copied and the copy verified before the upgrade, and 16.0.0 cannot open an upgraded store. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

Without the secret `LATTICE_PACKS_SIGNING_KEY`, each build signs its packs with a key of its own and trusts only those. A shared release key is not set up yet.

```text
dist/ltcai-16.1.0-py3-none-any.whl
dist/ltcai-16.1.0.tar.gz
dist/ltcai-16.1.0.vsix
ltcai-16.1.0.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_16.1.0_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_16.1.0_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_16.1.0_x64_en-US.msi
```

[Release notes](docs/releases/RELEASE_NOTES_v16.1.0.md).

## v16.0.0 — Spatial Intelligence Studio (2026-12-20)

Lattice AI 16.0.0 introduces **Spatial Intelligence Studio**: a full UI/UX overhaul across all 10 Web Studio screens (`SpatialShell`, dark/light spatial tokens, 100% Vitest coverage, <= 150 KiB initial JS gzip budget), a Three.js PBR 3D Knowledge Explorer powered by 7 Blender 5.3.1 procedural `.glb` assets, live chat `event: retrieval_edges` SSE beam tracing, 12 `/api/spatial/*` routes with pure-Rust `.glb` (`lattice-render::spatial::glb`) and governed OS-sandboxed Blender 5.3.1 `.blend` exports (SHA-256 TOFU pin + constant-time approval tokens), native **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** speculative decoding (`--spec-type draft-dflash2`) with read-only `POST /models/fit` and `MmprojCompatCache`, zero-worker native `ChatWorker` routing with clean `llama-server` shutdown reaping, and the bilingual 28-crate ownership & change-impact guide (`docs/CRATE_MAP.md`). Existing Brain data stays on `KG_DB_FORMAT_VERSION = 4` with additive trigger-free spatial tables (`spatial_bookmarks`, `spatial_export_jobs`). Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

```text
dist/ltcai-16.0.0-py3-none-any.whl
dist/ltcai-16.0.0.tar.gz
dist/ltcai-16.0.0.vsix
ltcai-16.0.0.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_16.0.0_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_16.0.0_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_16.0.0_x64_en-US.msi
```

[Release notes](docs/releases/RELEASE_NOTES_v16.0.0.md).

## v15.9.0 — Lean 33-Crate Core & Native Engine (2026-12-14)

The Rust workspace contains 33 crates with explicit ownership: `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle and routing, and `lattice-harness` owns governed orchestration. Studio, CLI, desktop and extensions use the Rust host; Python remains the optional MLX compute worker. Model assets require explicit installation and SHA-256 verification. Queries never download models.

This release audits all source languages, removes unused frontend exports and legacy CSS, unused worker wrappers, an unused editor write helper, obsolete vendor bundles and unused Cargo dependencies. Registered browser handlers, operator benchmarks, recovery paths and native engine APIs remain available. Existing Brain data needs no new migration for this cleanup. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

```text
dist/ltcai-15.9.0-py3-none-any.whl
dist/ltcai-15.9.0.tar.gz
dist/ltcai-15.9.0.vsix
ltcai-15.9.0.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_15.9.0_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_15.9.0_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_15.9.0_x64_en-US.msi
```

[Release notes](docs/releases/RELEASE_NOTES_v15.9.0.md).

## v15.8.0 — Verified Runtime & Studio (2026-12-13)

Users, sessions, invitations, permissions, hooks, agents, MCP, SSO, VPC and funnel state use revisioned rows in a private `local_state.sqlite`. Existing JSON is imported on first read, with compatibility mirrors on writes. Session keys are hashed before persistence. This database includes authentication state and stays outside shared Brain exports. Stop the host and back up the entire data directory for a consistent recovery. Restore the database and mirrors together.

Supply a reference passage with the multi-agent goal. The run model receives that passage. The source badge requires the verifier to cite the builder and the local grounding engine to support every detected claim in the builder answer. Check the authenticity of the reference yourself. Missing evidence or conflicting numbers require review.

Enter the input price on an approval card to estimate plan input cost and inspect the planned tool count. In the run inspector, select a trace.v2 file from the same run to replay steps and compare status, attempts and receipt counts with the current checkpoint. Replay executes no tools. Settings shows host reachability and the workspace network mode. Cloud-enabled chat can preview the outgoing context before sending.

Printed Korean scans use the bundled [PP-OCRv5 recognizer](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean). The host checks the SHA-256 of both model and dictionary before local inference. Upload a horizontal PNG or JPEG scan, or a scanned PDF with one JPEG per page. Processing covers up to eight eligible PDF pages and 64 text lines per page. Review complex layouts and low-confidence results manually.

Explain Selection sends the filename and selection to the authenticated `/agents/api/code/outline` endpoint. Rust parses the selection with the matching grammar. The chat prompt requests inline citations using those line ranges. Check model-generated line references against the original text.

Download a diagnostic report in Studio to inspect cache counters and recent redacted logs. Review the report before sharing it. HNSW now locks and updates graphs independently.

On first use a SQLite transaction splits the old state into `workspace_fields` and `workspace_entries`. The `workspace_os_state` view accepts legacy reads and writes. The original rows remain in `workspace_os_legacy`. Back up before upgrading and restore that backup when reverting.

On macOS or Linux, copy the extension ID from Chrome and run `ltcai pair-browser EXTENSION_ID`. This registers a Native Messaging host for that ID alone. Without a saved port the extension reads the loopback port and installation token from `~/.ltcai/host.json` on each connection. Click **Save connection** to grant access. The discovered token stays out of browser storage. A manually saved port takes precedence.

[Release notes](docs/releases/RELEASE_NOTES_v15.8.0.md).

Build artifacts — `dist/ltcai-15.8.0-py3-none-any.whl`, `dist/ltcai-15.8.0.tar.gz`, `ltcai-15.8.0.tgz`, `dist/ltcai-15.8.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.8.0_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.8.0_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.8.0_x64_en-US.msi`.

## v15.7.0 — Verified Runtime & Studio (2026-12-13)

- Release CI, npm host provisioning & Linux crate coverage: `scripts/verify_release_ci.mjs` proves exact checkout tree-SHA identity, PR head/merge-base, and complete CI job attempts before tagging or CD publication; `scripts/postinstall.mjs` and `bin/ltcai.js` use a centralized 5-target matrix, signed host manifests, versioned caches, and custom-binary preservation; `.github/workflows/ci.yml` enforces 52/52 Rust workspace crate coverage via `scripts/check_rust_ci.mjs`; and `.github/workflows/dependency-audit.yml` generates CycloneDX SBOMs for Rust, Tauri, and VS Code extension dependencies alongside hardened Windows installer signing/verification steps in `.github/workflows/release.yml`.
- Multi-agent ownership isolation, evidence-backed verification & Cloud key hardening: `multi_agent_registry.rs` binds verified owner/workspace scope on creation, re-checks membership on list/detail/stop/SSE (500ms live revocation via `access_revoked`), and preserves stop handles past 64 runs; `multi_agent_verify.rs` distinguishes `live`, `mock`, `unavailable`, and `error` roles, restricts `role_outputs` to `mode=mock`, and requires live evidence, source citations, tool receipts, and conflict resolutions before returning `completed`; and `rust/lattice-chat/src/cloud/keyref.rs` verifies keychain read-back, enforces explicit `allow_file_fallback` with Unix `0600` checks and serialized atomic writes, prevents key carry-over across provider/endpoint changes, and surfaces `key_storage` cleanup state without secrets.
- Unified runtime context, module decomposition & inference governance: unified `ExecContext`/`InferencePort` injection and immutable settings across `lattice-host`, `lattice-agent`, and `lattice-gateway-core`; split `servers.rs`, `runtime_api.rs`, and `orchestrator.rs` into focused `<1,000`-line modules; and added token/cost/KV memory admission governance plus 100-cycle cancellation recovery tests.
- Korean ingestion, retrieval quality & Studio UX: added synthetic `.hwp`/`.hwpx` corpus and fuzz targets with provenance and zero-reembed recovery; improved `bm25/fusion.rs`, `rerank.rs`, and `grounding.rs` to 1.000 Recall@5 and 0.919 MRR on the 320-query suite (0 workspace leaks) plus offline ONNX neural evaluation; surfaced truncation, pending OCR, trial failures, and XLSX Evidence sheets with keyboard-only controls; and gated PostgreSQL planning behind administrator consent.

[Release notes](docs/releases/RELEASE_NOTES_v15.7.0.md).

Build artifacts — `dist/ltcai-15.7.0-py3-none-any.whl`, `dist/ltcai-15.7.0.tar.gz`, `ltcai-15.7.0.tgz`, `dist/ltcai-15.7.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.7.0_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.7.0_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.7.0_x64_en-US.msi`.

## v15.6.0 — Complete Local Studio (2026-12-12)

- Full-length document ingestion & native Korean HWP/HWPX: lifted the 50,000-character parse cap via `native_parse_full` (`FULL_CONTENT_CHARS = 4,000,000`, `64 MiB` input limit, explicit `truncated` metadata, full PDF page extraction) while keeping `native_parse` unchanged for legacy parity fixtures; added pure-Rust `.hwpx` (OWPML XML paragraphs + structured tables) and `.hwp` 5.0 (OLE2/CFB `BodyText/Section*` raw-deflate UTF-16LE) parsers in `lattice-ingest-pipeline`, raised `DEFAULT_MAX_FILE_BYTES` from `4 MB` to `32 MB` across all 37 watched document extensions, and wired `.hwpx`/`.hwp` MIME/magic sniffing in `lattice-ingest`.
- Complete Web Studio authoring & Cloud API key management: added `POST /api/cloud/config` and `DELETE /api/cloud/config` in `lattice-chat` backed by OS keychain (`KeychainSecretStore`) with `0600` atomic fallback and secret-free audit logs; added `CloudProviderConfigForm` in `NetworkBoundaryPanel`; expanded **Work → Recipes → Taught tasks** (`TaughtTaskStudio.tsx`) with end-to-end spec creation, owner correction rule drafting, trial runs, activation, and rollback; added the interactive `WhatIfPanel` inside **Work → Workflows** for fixed-point cost-model breakpoint and ranking scenarios; and removed inactive Postgres "Scale mode" and "Private VPC" cards from System views while keeping 100.00% frontend test coverage.
- Generalizing task-spec rule engine, live multi-agent & neural RAG eval: hardened `lattice-core::task_spec::draft` against indirect prompt injection (zero-width stripping, fullwidth ASCII folding, expanded EN/KO override and role-hijack detectors) and generalized correction drafting across numeric units, ISO dates, honorifics, and owner-quoted cues; wired `lattice-platform-tools` multi-agent execution to run live local models via `WorkerClient::llm` with shared blackboard context (with deterministic fallback); and added `evaluate_versioned_dataset_retrieval_with_embeddings` in `lattice-retrieval-eval` for real non-hash neural embeddings.
- Packaging, desktop port resilience & safety-boundary policy: added SHA-256-verified `scripts/postinstall.mjs` release-binary hydration for `npm install -g ltcai`; updated production Tauri desktop builds (`src-tauri`) to fall back cleanly within bounded loopback range `127.0.0.1:4825..=4834` with all 10 explicit CSP and capability origins (zero wildcards); permitted Rust `// SAFETY:` invariant annotations and `///` / `//!` doc comments in `scripts/check_no_comments.mjs` and documented FFI/sandbox unsafe boundaries; and updated VS Code extension Quick Start docs.

[Release notes](docs/releases/RELEASE_NOTES_v15.6.0.md).

Build artifacts — `dist/ltcai-15.6.0-py3-none-any.whl`, `dist/ltcai-15.6.0.tar.gz`, `ltcai-15.6.0.tgz`, `dist/ltcai-15.6.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.6.0_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.6.0_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.6.0_x64_en-US.msi`.

## v15.5.0 — Peak Local Engine (2026-12-06)

- Local LLM engine & multimodal Qwen4 35B A3B: upgraded the pinned `llama.cpp` runtime and `lattice-engine-sys` FFI binding to `1.1.1` (build `12977`, commit `1579b0254`), added multimodal **Qwen4 35B A3B** (`unsloth/Qwen4-35B-A3B-GGUF` / `mlx-community/Qwen4-35B-A3B-oQ4e-mtp`) to `model_catalog.json` as the 48 GB+ flagship MoE recommendation while preserving 32 GB (`Qwen3.8 27B` / `Gemma 4 26B A4B`) and `Qwen3.6 35B A3B` compatibility, added split-GGUF secondary-shard filtering, automatic Qwen4 Engram SSD lazy offload (`--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`), and header-verified companion `--lora` auto-detection (`general.type=adapter` / `adapter.type=lora`). Measured on M5 32 GiB (`UD-IQ4_XS` + `mmproj-BF16.gguf` + `qwen4-35b-a3b-multilingual-fix.gguf`): `0/2,184` Hanzi characters in long-form Korean, accurate multimodal VLM description, `266.9 ms` warm TTFT median (−88.2% vs cold), `630.2 tok/s` prefill, `34.62 tok/s` median decode, and `3.16 GB` peak `phys_footprint`.
- Default-on Harness Kernel & `lattice-engine` FFI sidecar: promoted `ExecContext`, `InferenceGateway`, sealed `HarnessRouter`, `CapabilityStore`, `ReasoningPlanner`, `ConstraintPlanner`, `EngineArbiter`, and `ComputeController` to the default execution path (`LATTICEAI_LEGACY_INFERENCE=1` emergency switch only), enforcing 9 static boundary rules (`cargo xtask harness-boundary`, 0 blocking violations). Added opt-in `lattice-engine-sys` (`--features native-llama`) wired to `lattice-engine::sidecar` with fork/rewind/state-restore parity and greedy token identity against `llama-completion` build 12977.
- MLX worker prompt caching & fit planning: verified WP1.4 multi-turn MLX prompt caching on M5 Metal GPU (`Llama-3.2-3B-Instruct-4bit` `mlx_lm` warm TTFT p50 `282.4 ms -> 116.3 ms`, −58.8%, 94.1% reuse; `mlx_vlm` APC added and measured separately on hybrid `Qwen3.8-27B-4bit`). Added `lattice-model-manifest` (GGUF/safetensors header parsers with `cargo-fuzz` CI targets), hardware-measured `FitPlanner` (actionable 422/503 bilingual refusal with catalog alternatives), `ngram-simple` dense speculative decoding default (3.96× on code edits, 72/72 identical), and verified WP1.2 loop-guard rate (`0/323` = `0.000%` real-model repetition loops).
- Resource governor, memory representations & 52-crate layered split: added `lattice-resource` (`MemoryBudgetPlan`, `PressureLadder`, `MemoryLedger`, `CpuGovernor::spawn_cpu`, L3/L4 background scheduler pause), flat HNSW blocks + streaming SQLite snapshots + quantized `VectorStore` (`F32`/`F16`/`I8`) + BM25 `u32` `SymbolTable` / CSR adjacency, and completed the 3-pass crate split with cross-crate re-export shims retired (52 crates, 0 `layers` warnings, critical path reduced from 170,186 / 60.2% to 70,106 / 22.7%). Measured Phase 0 D4 KV precision matrices (35B-A3B GGUF + 3B MLX) and Phase 0 D5 allocator benchmarks across macOS, Linux, and Windows (`docs/PERFORMANCE.md`).

[Release notes](docs/releases/RELEASE_NOTES_v15.5.0.md).

Build artifacts — `dist/ltcai-15.5.0-py3-none-any.whl`, `dist/ltcai-15.5.0.tar.gz`, `ltcai-15.5.0.tgz`, `dist/ltcai-15.5.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.5.0_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.5.0_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.5.0_x64_en-US.msi`.

## v15.4.0 — Teach by Example (2026-12-03)

- Teach by example: `lattice-core::task_spec` stores versioned task specs (draft → trial → active → retired, owner-only edits, model-proposed rules refused), activates a revision only after its trial cases pass, pins the revision on every run, and rolls back to the previous active revision. The field adjudicator checks values against source sentences, reports unsupported owners as undecided, cross-checks amounts, refuses instructions found inside documents, and retries only the failed fields once. Nine `/api/brain/task-specs/*` routes ship with OpenAPI contracts, corrections are recorded in `knowledge_corrections`, and active rules are projected as `skill.*` packages under `data_dir/task_skills` for the agent catalog, the harness registry, and MCP (installed skills always win a name collision). The Web app adds **Work → Recipes → Taught tasks** with rollback.
- Numbers and what-if: `lattice-core::numeric` normalizes thousands separators, Korean unit multipliers (thousand, ten thousand, hundred million, trillion), accounting negatives, and signs into exact fixed-point decimals for grounding, and `ComputedReceipt` makes a Rust-computed value first-class evidence. `lattice-core::scenario` with `/api/brain/whatif/*` computes break-even points and rankings and holds back mismatched units or currencies; scenarios live in `whatif_scenarios`, separate from the fact graph. `lattice-render::xlsx` adds multi-sheet workbooks, exact `Cell::Fixed` values with per-precision number formats, and an Evidence sheet.
- Harness: weak models get `ToolCallingMode::Guided` (numbered menu plus one-line arguments, refusing to invent required arguments) as the last cascade step, and a plain-text reply is no longer promoted to a final answer. The measurement contract (`lattice-harness-api::measurement`) records signals with observation counts, expiry, and cache keys, and the backend prober scores a numbered-choice trial with the agent parser. `/harness/run` resolves the workspace and viewer so retrieval never returns another user's private document, and `skill.*` / `mcp.*` catalog tools are projected read-only into the harness registry.
- Durable workflows can hand off to another model: `kernel::workflow::handoff` builds a SHA-256-bound `lattice.workflow.handoff.v1` checkpoint of completed steps, open questions, evidence nodes, and approval receipts, and `DurableWorkflowStore::accept_handoff` refuses a tampered, foreign, or diverged run.
- Memory and retrieval: harness memory promotions and reinforced supersessions are staged in `memory_reviews` and applied only on approval; recall filters in SQL and keeps a bounded top-k. Collection runs persist in `collection_runs` (local-only, 128 per owner) and report `change { first_run, changed, added, removed }` across restarts. Structure overlay nodes inherit `private` visibility.
- Ingestion: PDF parsing walks nested form XObjects, counts image regions and broken glyphs, and classifies each page and the document as text, scanned, mixed, or empty; scanned pages request OCR from a provider injected with `LocalFilesState::with_ocr_provider` (no OCR engine ships). Folder jobs checkpoint a plan and a page cursor, and `job_resume` continues an interrupted job from the last completed path.
- Runtime: unloading the last llama.cpp or vLLM model stops the server process the host started (`process_released`). `ltcai` installs the Python MLX worker only on Apple Silicon with `LATTICEAI_ENABLE_MLX=1` and runs with zero Python processes elsewhere. The MLX worker streams tokens incrementally, passes system prompts to `mlx_vlm`, applies temperature and stop sequences, and serializes Metal calls. `.latticebrain` backups now include the durable-workflow and harness-memory databases and ledger row counts, verified by checksum and restored with a pre-restore snapshot.
- Documentation: the surface parity matrix replaces the retired Telegram bot column with the CLI and MCP surfaces.

[Release notes](docs/releases/RELEASE_NOTES_v15.4.0.md).

Build artifacts — `dist/ltcai-15.4.0-py3-none-any.whl`, `dist/ltcai-15.4.0.tar.gz`, `ltcai-15.4.0.tgz`, `dist/ltcai-15.4.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.4.0_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.4.0_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.4.0_x64_en-US.msi`.

## v15.3.1 — Native Runtime, Living Studio (2026-12-02)

- Routes every sandboxed run through the Rust harness: the new `lattice-harness-api` `sandbox` contract (`SandboxIsolation`, `SandboxReport`, `SandboxViolation`, `SandboxExecutor::isolation()`, `ExecResult.isolation` / `diagnostics`) and `lattice-harness::sandbox::GovernedSandbox` refuse runs whose filesystem, network, or process-limit isolation cannot be enforced (`sandbox_denied`) and classify violations; `GET /harness/status` reports `sandbox` readiness.
- Linux `bwrap` now installs a real seccomp-bpf filter (x86_64/aarch64) through a sealed `memfd` passed as `--seccomp <fd>`. 15.3.0 declared seccomp but passed no filter. `loopback_only` keeps a private network namespace, and output over `max_output_bytes` is spooled with handles.
- Windows children are created suspended and resumed only after a checked `AssignProcessToJobObject`; a failed assignment terminates them. Each run uses its own AppContainer profile with minimal, revoked-after-run ACLs on the read/write roots and no network capabilities when the network is denied. Oversized output is spooled.
- `EmbeddedSlot::load()` serializes loads with `load_lock`, keeps `snapshot()` / `acquire()` non-blocking while weights load, resets `starting` through a drop guard on cancellation, and discards weights when an engine is turned off mid-load. `EngineTogglesCard` surfaces toggle failures through the actionable error dialog with retry.

[Release notes](docs/releases/RELEASE_NOTES_v15.3.1.md).

Build artifacts — `dist/ltcai-15.3.1-py3-none-any.whl`, `dist/ltcai-15.3.1.tar.gz`, `ltcai-15.3.1.tgz`, `dist/ltcai-15.3.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.3.1_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.3.1_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.3.1_x64_en-US.msi`.

## v15.3.0 — Native Runtime, Living Studio (2026-12-02)

- Completes the full Rust-native runtime migration: `lattice-host` natively serves `/health`, `/models`, `/models/load`, `/models/unload/*model_id`, `/engines/prepare-model*`, `/agent/llm`, `/worker/llm/stream`, `/worker/sysinfo`, `/worker/asr` (`whisper-rs` + `symphonia`), `/worker/extract`, and `/worker/parse` (`pdfium-render` + table reconstruction parity-verified against `pdfplumber`). Deletes `lattice_brain/`, `scripts/*.py`, and non-MLX Python modules, reducing `latticeai/` and `rust/fixtures/worker_allowlist.json` strictly to the 6-route Apple Silicon MLX worker with explicit On/Off lifecycle (no idle auto-shutdown).
- Adds global harness unified engine On/Off (`EngineController`, `GET /harness/engines`, `POST /harness/engines/{engine}/{on|off}`) across `mlx`, `llama_cpp`, `ort`, `whisper`, and `pdfium`, paired with per-engine memory usage and On/Off toggles in `BrainVitalPill.tsx`, `System.tsx`, and `HarnessPanel.tsx`.
- Adds Linux `bwrap` (`LinuxBwrapExecutor`) and Windows Job Object / AppContainer (`WindowsJobExecutor`) sandbox executors in `rust/lattice-sandbox`, consolidates static/version/release checks into `rust/xtask` (`cargo xtask`), and updates CI workflows and bilingual documentation to `15.3.0`.

[Release notes](docs/releases/RELEASE_NOTES_v15.3.0.md).

Build artifacts — `dist/ltcai-15.3.0-py3-none-any.whl`, `dist/ltcai-15.3.0.tar.gz`, `ltcai-15.3.0.tgz`, `dist/ltcai-15.3.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.3.0_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.3.0_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.3.0_x64_en-US.msi`.

## v15.2.1 — Native Runtime, Living Studio (2026-12-01)

- Adds an automated `windows-installer` job (`windows-latest`, `src-tauri/tauri.windows.conf.json`) to `.github/workflows/release.yml` to build and attach Windows NSIS (`.exe`) and MSI (`.msi`) Tauri desktop installers alongside the macOS Apple Silicon DMG, VS Code extension (`.vsix`), PyPI wheel/sdist, and npm tarball.
- Extends `scripts/stage_release_assets.py` and `scripts/validate_release_artifacts.py` to stage, sidecar-hash (`.sha256`), and verify Windows NSIS and MSI installers inside `SHA256SUMS-15.2.1.txt` prior to GitHub Release publication and `publish.yml` CD dispatch.
- Regenerates `output/release/v15.2.1` release evidence and synchronizes all 49 version manifests, OpenAPI artifacts, and English/Korean documentation to `15.2.1`.

[Release notes](docs/releases/RELEASE_NOTES_v15.2.1.md).

Build artifacts — `dist/ltcai-15.2.1-py3-none-any.whl`, `dist/ltcai-15.2.1.tar.gz`, `ltcai-15.2.1.tgz`, `dist/ltcai-15.2.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.2.1_aarch64.dmg`, `src-tauri/target/release/bundle/nsis/Lattice AI_15.2.1_x64-setup.exe`, `src-tauri/target/release/bundle/msi/Lattice AI_15.2.1_x64_en-US.msi`.

## v15.2.0 — Native Runtime, Living Studio (2026-12-01)

- Adds native ONNX image captioning (`POST /harness/images/caption`) and text-to-image diffusion generation (`POST /harness/images/generate`) in `lattice-rag` and `lattice-host`, with a curated SHA-256 recommended model catalog (`GET /harness/models/recommended`), modality status (`GET /harness/modalities`), policy/kill-switch gates, and output verification while keeping text search independent.
- Introduces the structured `ActionableError` contract (`lattice-harness-api` `actionable.rs`) and background model setup job tracking (`POST /harness/models/setup`, `GET /harness/models/setup/progress`, `POST /harness/models/setup/cancel`), paired with the unified bilingual (`ko`/`en`) frontend `ActionableErrorDialog` (wrapping `UnavailableModelDialog`) for 1-click download, SHA-256 verification, cancellation, automatic retry, and non-model remediation without exposing raw HTTP 503/500 statuses or stack traces.
- Removes the unused legacy `latticeai/services/p_reinforce.py` module and regenerates `frontend/openapi.json` and `frontend/src/api/openapi.ts`.

[Release notes](docs/releases/RELEASE_NOTES_v15.2.0.md).

Build artifacts — `dist/ltcai-15.2.0-py3-none-any.whl`, `dist/ltcai-15.2.0.tar.gz`, `ltcai-15.2.0.tgz`, `dist/ltcai-15.2.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.2.0_aarch64.dmg`.

## v15.1.0 — Native Runtime, Living Studio (2026-12-01)

- Introduces an opt-in, model-agnostic Rust harness for model backends, retrieval, memory, constrained execution, macOS interaction, IPC, and evaluation.
- Removes the Python torch search stack, Python pointer control, and duplicated tool governance. The Rust host runs text and image embedding and text reranking through ONNX Runtime. Install verified model files explicitly before enabling vector search and rebuild indexes for the new model. Image search is supported; image captioning is not.
- Updates the desktop to Tauri 2.13 and the dialog plugin to 2.9.0. Linux GTK dependencies now select glib 0.22.11 instead of the version affected by GHSA-wrw7-89jp-8q8g. macOS and Windows use their native desktop stacks.

- Upgrading from 15.0.x: back up the data directory, use the native ONNX [installation and reindex procedure](docs/OPERATIONS.md), and check search status before enabling vector workloads. Windows role transport stays inside the host; Unix private sockets authenticate peers. Role separation is not per-role OS process isolation.

[Release notes](docs/releases/RELEASE_NOTES_v15.1.0.md).

Build artifacts — `dist/ltcai-15.1.0-py3-none-any.whl`, `dist/ltcai-15.1.0.tar.gz`, `ltcai-15.1.0.tgz`, `dist/ltcai-15.1.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.1.0_aarch64.dmg`.

## v15.0.2 — Native Runtime, Living Studio (2026-11-30)

- Updated the Tauri desktop dependency `serde_with` from `3.17.0` to `3.25.0` in `src-tauri`. ([PR #87](https://github.com/TaeSooPark-PTS/LatticeAI/pull/87))

[Release notes](docs/releases/RELEASE_NOTES_v15.0.2.md).

Build artifacts — `dist/ltcai-15.0.2-py3-none-any.whl`, `dist/ltcai-15.0.2.tar.gz`, `ltcai-15.0.2.tgz`, `dist/ltcai-15.0.2.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.2_aarch64.dmg`.

## v15.0.1 — Native Runtime, Living Studio (2026-11-30)

- Hugging Face downloads require commit pins by default, verify SHA-256 digests where available, and retain offline loading of cached models.
- Local inference requests accept HTTP and HTTPS URLs only, including redirects. Bandit no longer reports B615 or B310 in the Python worker.
- Added a one-page developer guide in English and Korean and simplified both READMEs.

[Release notes](docs/releases/RELEASE_NOTES_v15.0.1.md).

Build artifacts — `dist/ltcai-15.0.1-py3-none-any.whl`, `dist/ltcai-15.0.1.tar.gz`, `ltcai-15.0.1.tgz`, `dist/ltcai-15.0.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.1_aarch64.dmg`.

## v15.0.0 — Native Runtime, Living Studio (2026-11-29)

- Added the `lattice-render` Rust crate, native PDF extraction (`360.68x` speedup) + 4 Tree-sitter ASTs, direct `llm_http`/`embed_http`, SQLite `cloud_budget_ledger`, SIMD `LATHNSW1` + Leiden Global GraphRAG (`/api/brain/communities`, `/api/search/global`), and 3D Brain Explorer layout (`dim=3d`, `CommunitiesPanel.tsx`, `?node=` deep links).
- Shipped SQLite `durable_workflow_runs`, `MultiAgentRunner` (5-role Blackboard + 25 native tools), outbound MCP client (`/mcp/servers/{id}/{discover,call}`), SSE workflow streaming, `/api/realtime/ws` replay, SQLite `audit_events` SIEM export, and ReactFlow DAG Studio + `StepInspectorDrawer` + linear Myers diff.
- Slimmed Python worker to `16` compute routes ahead of the `451`-path / `496`-op `lattice-host` gateway, shipped native `ltcai` CLI + `/host/metrics` + Tauri 2.11 tray/shortcuts/deeplinks, and updated VS Code & Browser extensions.

[Release notes](docs/releases/RELEASE_NOTES_v15.0.0.md).

Build artifacts — `dist/ltcai-15.0.0-py3-none-any.whl`, `dist/ltcai-15.0.0.tar.gz`, `ltcai-15.0.0.tgz`, `dist/ltcai-15.0.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.0_aarch64.dmg`.

## v14.9.0 — Native Paths, Inspectable Runs (2026-11-29)

- Moved HNSW vector search (`lattice-retrieval`), rule extraction (`lattice-core::extract`), HTML/OOXML parsing (`lattice-ingest::parse`), and 2D force-directed graph layout (`graph_layout.rs`) natively into Rust with parity and speedup gates.
- Shipped the durable Workflow Run Inspector (`RunInspector.tsx`, `StepTimeline.tsx`, `lattice.workflow.trace.v2` trace export, 3 manual step retries with `manual_retries_remaining`) and Saved Searches / Smart Collections (`collections_api`, `SavedCollections.tsx`, `SaveSearchButton.tsx`, `CommandPalette.tsx`).
- Defaulted Brain Care and Settings archive import to `merge`, enforced dry-run preview + confirmation for `replace`, bounded hybrid token reservations/SSE/restore runtime paths, wired shared `CloudBudgetMeter` and folder watch pause/resume timeline events, and enforced exact artifact validation/signing.

[Release notes](docs/releases/RELEASE_NOTES_v14.9.0.md).

Build artifacts — `dist/ltcai-14.9.0-py3-none-any.whl`, `dist/ltcai-14.9.0.tar.gz`, `ltcai-14.9.0.tgz`, `dist/ltcai-14.9.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.9.0_aarch64.dmg`.

## v14.8.0 — Safe Restore, Reliable Runs (2026-11-29)

- Encrypted archive merge preserves existing attachments and adds imported files after validating any name collisions.
- Workflow conditions evaluate run inputs and completed step outputs. Approval resumes the gated step and preserves prior results.
- Workspace switches cancel pending conversation loads and discard stale responses.
- Hub model loading honors the selected revision and verifies configured SHA-256 digests for cached assets. Managed downloads record their completed commit.
- Archive imports invalidate native HNSW caches so restored vectors can be found immediately.
- The activity panel resolves the backend origin before opening its server-sent event stream.

[Release notes](docs/releases/RELEASE_NOTES_v14.8.0.md).

Build artifacts — `dist/ltcai-14.8.0-py3-none-any.whl`, `dist/ltcai-14.8.0.tar.gz`, `ltcai-14.8.0.tgz`, `dist/ltcai-14.8.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.8.0_aarch64.dmg`.

## v14.7.0 — Private Scope, Verified Index (2026-11-28)

Added per-owner `private` documents and notes inside workspaces across `lattice-core`, `lattice-retrieval`, `lattice-ingest`, `lattice-platform`, and Brain ingestion UI/API with owner-scoped node/concept IDs and cross-surface isolation. Flipped `LATTICEAI_VECTOR_INDEX` default to `hnsw` after verifying recall@10 on `datasets/rag_eval_v1.json` (`baseline=1.0000`, 5 churn rounds `[0.9990625, 0.9984375, 0.9978125, 0.99625, 0.9965625]`). Completed Hugging Face revision pinning and SHA-256/LFS digest verification with explicit unpinned override controls; improved small-model multi-source synthesis (`synthesis.rs`) with structured `[S1]`..`[Sn]` scaffolding and fail-closed `NEEDS_REVIEW` coverage verification; added opt-in `LATTICEAI_SELF_MODEL_LLM_REFINER` proposal refinement and `desk::open_keys_in` snoozed-suppression regression test; and shipped the Brain Network share UI panel in `BrainGovernanceHub`.

Release notes: [docs/releases/RELEASE_NOTES_v14.7.0.md](docs/releases/RELEASE_NOTES_v14.7.0.md).

Build artifacts: `dist/ltcai-14.7.0-py3-none-any.whl`, `dist/ltcai-14.7.0.tar.gz`, `ltcai-14.7.0.tgz`, `dist/ltcai-14.7.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.7.0_aarch64.dmg`.

## v14.6.0 — Within Your Scope (2026-11-28)

`brain_event` automations are now owner-scoped by default (`owner_scope: "self"`). A `"workspace"` scope fires on shared items owned by others, never on private or conversation items, and never across workspaces. Existing multi-user triggers that watched colleagues' uploads must be set to the **Workspace** scope; single-user installs are unaffected. New `source_types` and `title_contains` filters ship with a UI form. Fixed: dismissed or approved synthesis proposals no longer stay `pending` and block re-proposals (stale `effective_status`). Hugging Face revision pinning is now applied on download and load paths (`LATTICEAI_HF_REVISIONS` overrides); silent `TypeError` retries that dropped endpoint, token, or revision were removed. Models already downloaded are not re-pinned, and unpinned repositories still use `main`. The hooks catalog reports honest `executed`, `implementation`, and `not_executed_reason` fields. UI: the command palette opens conversation hits and has a top-bar button; search results are actionable; a memory manager (view, add, search, forget); an honest "Save to Brain" status; a document library with filter and preview; run history filters including cancelled, show more, and an error state. Tests add an HNSW churn recall test. Known gap: private documents inside a workspace are not implemented (see docs/ROADMAP.md). This release does not add private uploads and makes no such claim.

Release notes: [docs/releases/RELEASE_NOTES_v14.6.0.md](docs/releases/RELEASE_NOTES_v14.6.0.md).

Build artifacts: `dist/ltcai-14.6.0-py3-none-any.whl`, `dist/ltcai-14.6.0.tar.gz`, `ltcai-14.6.0.tgz`, `dist/ltcai-14.6.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.6.0_aarch64.dmg`.

## v14.5.0 — Living Automations (2026-11-27)

Enabled `interval` and `brain_event` automations now arm and execute via `workflow_designer/triggers/`, dispatch on non-duplicate `GraphWriter` ingests, stage drafts in Review Center, and return real `armed` rows on `GET /workflows/api/triggers`. Added provenance/trust-aware "latest" ranking (`temporal/trust.rs`, `frontmatter.rs`, legacy-schema-safe SQLite reads) and active citation feedback ranking adjustments (`correction_signals.rs`, `temporal/signals.rs`). Shipped `POST /api/portability/vault` Markdown/Obsidian ZIP export with Settings UI (`431` paths / `474` operations), unified Capture Import Sources UI (Obsidian/Notion/Git/Mail), searchable Conversation Library with Markdown export, workflow run history/replay, export-download and stop-button fixes, bulk review actions, date/historical search filters, and one-click "not a good source" feedback.

Release notes: [docs/releases/RELEASE_NOTES_v14.5.0.md](docs/releases/RELEASE_NOTES_v14.5.0.md).

Build artifacts: `dist/ltcai-14.5.0-py3-none-any.whl`, `dist/ltcai-14.5.0.tar.gz`, `ltcai-14.5.0.tgz`, `dist/ltcai-14.5.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.5.0_aarch64.dmg`.

## v14.4.0 — Measured Retrieval (2026-11-27)

First release measured with the real EmbeddingGemma 2 and `BAAI/bge-reranker-v2-m3` weights. Fixed the defects that measurement exposed: "latest" questions keep the answer (recency only reorders the answer), workspace scope is applied before the top-k cut in the no-worker vector lane, hybrid search, memory recall and the HNSW index, `LATTICEAI_RERANK_CANDIDATES` up to 64 works, the reranker is warmed at worker start, and concurrent cold requests load the embedding model once. `pip install "ltcai[rag]"` installs `torchvision`. The v14.3.0 hash gates, which were measured with the vector lane inactive, are re-measured with the seeding fixed and raised, and the chat-path and nightly evaluations use the product retriever. 3D Living Brain labels follow the label mode, WebGL context loss pauses and resumes rendering, and hover picking runs at most once per frame.

Release notes: [docs/releases/RELEASE_NOTES_v14.4.0.md](docs/releases/RELEASE_NOTES_v14.4.0.md).

Build artifacts: `dist/ltcai-14.4.0-py3-none-any.whl`, `dist/ltcai-14.4.0.tar.gz`, `ltcai-14.4.0.tgz`, `dist/ltcai-14.4.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.4.0_aarch64.dmg`.

## v14.3.0 — Temporal Synthesis (2026-11-27)

Fixed post-send desktop chat collapse, `Cmd/Ctrl+K` "Today's briefing" cross-route drawer opening, 2D Memory Graph "Show superseded" filtering, and command palette keyboard scrolling; upgraded chat retrieval with IDF/BM25F relevance ranking, true `as_of` point-in-time valid-time filtering and year-only parsing, stricter Self-RAG coverage abstention, and CI chat-path ratchet floors (`R@5 0.9194 → >=0.98`, `MRR 0.6122 → >=0.85`, `nDCG@10 0.6826 → >=0.87`, `temporal_ordering` `R@5 0.600 → >=0.99`, `MRR 0.267 → >=0.79`); and closed six multi-user privacy and integrity findings across share bundle export/import, scoped temporal prefilters, scope-before-`LIMIT` graph/brain/search queries, fail-closed Chronicle viewer filtering, and indexed supersede-on-ingest identity lookups.

Release notes: [docs/releases/RELEASE_NOTES_v14.3.0.md](docs/releases/RELEASE_NOTES_v14.3.0.md).

Build artifacts: `dist/ltcai-14.3.0-py3-none-any.whl`, `dist/ltcai-14.3.0.tar.gz`, `ltcai-14.3.0.tgz`, `dist/ltcai-14.3.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.3.0_aarch64.dmg`.

## v14.2.0 — Temporal Synthesis (2026-11-27)

Rebuilt retrieval around time: token, AST and parent-child chunking with contextual prefixes; EmbeddingGemma 2 through the new `auto` embedding default and optional `rag` extra; cross-encoder reranking with RRF fallback; two-stage temporal ranking with `sort_by`, time-intent prefilters and `SUPERSEDES` handling; history-aware query rewrite, MMR and a Self-RAG gate in chat; a 3D living brain view, fixed-viewport desktop shell and command palette; the `ltcai search` CLI; and fixes for a multi-user conversation leak, upload and folder ownership, and shared-bundle import. Real EmbeddingGemma 2 and reranker model loading was not verified in the build environment.

Release notes: [docs/releases/RELEASE_NOTES_v14.2.0.md](docs/releases/RELEASE_NOTES_v14.2.0.md).

Build artifacts: `dist/ltcai-14.2.0-py3-none-any.whl`, `dist/ltcai-14.2.0.tar.gz`, `ltcai-14.2.0.tgz`, `dist/ltcai-14.2.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.2.0_aarch64.dmg`.

## v14.1.2 — Living Synthesis (2026-11-25)

Enforced a repository-wide zero-comments standard across all tracked source files: stripped all human-written inline comments, block comments, docstrings, JSDoc, and suppression directives (`# noqa`, `# type: ignore`, `// @ts-expect-error`, `// eslint-disable`, `/* @vite-ignore */`, etc.) while preserving only machine-parsed directives (`#!/usr/bin/env ...` and `/// <reference ... />`); resolved every surfaced lint, type-check, and Clippy issue directly in source code without weakening any global config; added `npm run check:no-comments` (`scripts/check_no_comments.mjs`) to `npm run lint` and `.github/workflows/ci.yml`; and documented the permanent no-comments policy in `AGENTS.md`, `CONTRIBUTING.md`, and their Korean mirrors.

Release notes: [docs/releases/RELEASE_NOTES_v14.1.2.md](docs/releases/RELEASE_NOTES_v14.1.2.md).

Build artifacts: `dist/ltcai-14.1.2-py3-none-any.whl`, `dist/ltcai-14.1.2.tar.gz`, `ltcai-14.1.2.tgz`, `dist/ltcai-14.1.2.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.1.2_aarch64.dmg`.

## v14.1.1 — Living Synthesis (2026-11-25)

Completed the zero-technical-debt pass across Python formatting, complexity enforcement, server i18n ratcheting, and container hygiene: formatted all 219 Python files with `ruff format .` in a dedicated format-only commit (`55ba57c381a433066fd94434c3a6250c4a1beb59`), recorded it in `.git-blame-ignore-revs` for clean `git blame`, and wired `ruff format --check .` into `npm run lint:python` and CI; decomposed `create_models_router` (`latticeai/api/models.py`) and `create_worker_compute_router` (`latticeai/api/worker_compute.py`) into focused module-level helpers, removed all remaining `"C901"` per-file ignores in `pyproject.toml` so McCabe `max-complexity = 20` is enforced globally with zero exemptions, and split `/worker/extract` tests into `tests/unit/test_worker_compute_extract.py` under the 1,000-line ceiling; audited and registered `worker_compute_render.py` and `worker_resilience.py` in `NON_ROUTER_HELPERS` and tightened `scripts/check_server_i18n.mjs` to fail closed (`exit 1`) on any future unclaimed `latticeai/api/*.py` module (`0 unclaimed`); and added explicit `--chown=lattice:lattice --chmod=0755` to the `lattice-host` binary copy in `Dockerfile`.

Release notes: [docs/releases/RELEASE_NOTES_v14.1.1.md](docs/releases/RELEASE_NOTES_v14.1.1.md).

Build artifacts: `dist/ltcai-14.1.1-py3-none-any.whl`, `dist/ltcai-14.1.1.tar.gz`, `ltcai-14.1.1.tgz`, `dist/ltcai-14.1.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.1.1_aarch64.dmg`.

## v14.1.0 — Living Synthesis (2026-11-25)

Resolved both critical v14.0.0 regressions and completed full-stack static-analysis and documentation hardening: unified Rust ↔ Python timestamps onto offset-free UTC (`YYYY-MM-DDTHH:MM:SS`) across `clock.rs`, `lattice_brain/utils.py`, and `_kg_fsutil.py` with zero-skew regression tests under `Asia/Seoul`, `America/New_York`, and `UTC`; introduced `PortPolicy` (`PinnedProduction` vs. `AllowDynamicFallback`) in `src-tauri` so production desktop builds fail fast on port `4825` conflicts instead of silently drifting off the pinned CSP/capability origin; narrowed all broad `except Exception` / `# noqa: BLE001` catches across Python, enabled Ruff `"BLE"` globally, lowered McCabe `max-complexity` from `30` to `20`, and minimized Bandit per-file ignores while keeping production `S608` active; moved CSRF error strings into `rust/lattice-auth/src/messages.rs` with a structured `CsrfReason` enum and simplified infallible Tauri commands (`backend_status`, `shutdown_backend`) to return `BackendStatus` directly; enabled TypeScript 7 `"noUncheckedIndexedAccess": true` across 68 frontend files (457 errors resolved at 100% Vitest coverage across 113 files / 1,852 tests); enabled the Playwright `visual` smoke job on pull requests as well as pushes to `main`; and refreshed all canonical, reference, and Korean mirror Markdown documentation to `v14.1.0`.

Release notes: [docs/releases/RELEASE_NOTES_v14.1.0.md](docs/releases/RELEASE_NOTES_v14.1.0.md).

Build artifacts: `dist/ltcai-14.1.0-py3-none-any.whl`, `dist/ltcai-14.1.0.tar.gz`, `ltcai-14.1.0.tgz`, `dist/ltcai-14.1.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.1.0_aarch64.dmg`.

## v14.0.0 — Living Synthesis (2026-11-25)

Completed full-stack v14.0.0 security, concurrency, packaging, and CI/CD hardening: upgraded `lattice-auth` to versioned `$scrypt$` `Result`-based hashing, bounded rate limiting with unified HTTP `429` + `Retry-After` responses, and standardized English CSRF denials; eliminated all `unsafe` `libc` clock calls from `lattice-core` with pure-Rust UTC calendar arithmetic; offloaded blocking filesystem/session I/O in `lattice-ingest`/`lattice-chat` to `spawn_blocking`, bounded `cloud/budget` and `NativeHnswIndex` caches, hardened `lattice-jobs` partial-drain stats and `/host/jobs` loopback/Bearer guards, and made `lattice-host` proxy creation fail-closed without `std::env::set_var`; platform-guarded Apple Silicon MLX extras and re-enabled Ruff security rules in `pyproject.toml`; enabled strict TypeScript 7 compiler flags and extracted `AppRouteView.tsx` at 100% Vitest coverage; serialized Tauri gateway lifecycle with pinned `127.0.0.1:4825` CSP/capabilities; hardened VS Code and browser extensions; added real `windows-latest` Rust workspace tests, `macos-latest` Tauri tests, and digest-pinned multi-stage `Dockerfile` smoke checks in CI; and modernized all architecture documentation (`ARCHITECTURE.md`, `docs/architecture.md`, Korean mirrors, and crate maps) to `14.0.0`.

Release notes: [docs/releases/RELEASE_NOTES_v14.0.0.md](docs/releases/RELEASE_NOTES_v14.0.0.md).

Build artifacts: `dist/ltcai-14.0.0-py3-none-any.whl`, `dist/ltcai-14.0.0.tar.gz`, `ltcai-14.0.0.tgz`, `dist/ltcai-14.0.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.0.0_aarch64.dmg`.

## v13.9.0 — Living Synthesis (2026-11-24)

Resolved all six PR #69 security and integrity findings (strict workspace-scoped integrity checks and repairs with admin-gated global mode, routing all Brain writes through the shared `Store` single-writer pool, workspace ownership validation for all node/edge/correction/merge targets, Windows handle-pinned component-by-component TOCTOU-safe I/O, claim-level grounding & fabricated-citation penalty gate in `run_real_model_rag_eval.py`, and posture-gating `/host/diagnostics`), folded all 16 Digital Brain extension routes directly into `brain_api::MOUNTED` and `memory_brain.json` with regenerated `frontend/src/api/openapi.ts`, built five dedicated interactive React Brain Governance panels with Vitest coverage, and wired `.github/workflows/nightly-rag-eval.yml`.

Release notes: [docs/releases/RELEASE_NOTES_v13.9.0.md](docs/releases/RELEASE_NOTES_v13.9.0.md).

Build artifacts: `dist/ltcai-13.9.0-py3-none-any.whl`, `dist/ltcai-13.9.0.tar.gz`, `ltcai-13.9.0.tgz`, `dist/ltcai-13.9.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.9.0_aarch64.dmg`.

## v13.8.0 — Living Synthesis (2026-11-24)

Completed the full Digital Brain Platform hardening roadmap (P0–P3): authentic RAG evaluation separating deterministic fixtures from live local/cloud model runs with a versioned 320-query benchmark dataset (`datasets/rag_eval_v1.json`), unified Knowledge Graph integrity checker & fault-injection repair engine (`lattice-core::integrity`), type-scoped/fuzzy Entity Resolution with persistent audit trail & selective rollback (`entity_resolution_ext`), OS-level fd-confined `O_NOFOLLOW` TOCTOU-safe sandbox (`safe_io.rs`) & PII/secret-redacted cloud egress, Embedding Model Registry with shadow re-indexing/cutover/rollback, least-privilege 5-role Multi-Agent orchestrator (`multi_agent.rs`), Knowledge Learning Loop (`learning_loop.rs`), incremental OS watch move/pause delivery, `Origin Country → Vendor → Execution` Model Library UX, worker health-watchdog + redacted `/host/diagnostics`, topic clusters/gaps, `Modality::Video`, audit retention pruning, and offboarding revocation receipts.

Release notes: [docs/releases/RELEASE_NOTES_v13.8.0.md](docs/releases/RELEASE_NOTES_v13.8.0.md).

Build artifacts: `dist/ltcai-13.8.0-py3-none-any.whl`, `dist/ltcai-13.8.0.tar.gz`, `ltcai-13.8.0.tgz`, `dist/ltcai-13.8.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.8.0_aarch64.dmg`.

## v13.7.2 — Living Synthesis (2026-11-24)

Migrated all callers across the Rust workspace (`lattice-host`, `lattice-chat`, `lattice-platform`, `lattice-agent`, `lattice-retrieval`, `src-tauri`, and all integration tests) to canonical domain module paths (`lattice_platform::<domain>::*`, `lattice_agent::<group>::*`), removed the obsolete flat crate-root `pub use` compatibility maps from `lattice-agent` and `lattice-platform`, and removed the last unused `lattice_chat::crate_ready()` scaffold stub.

Release notes: [docs/releases/RELEASE_NOTES_v13.7.2.md](docs/releases/RELEASE_NOTES_v13.7.2.md).

Build artifacts: `dist/ltcai-13.7.2-py3-none-any.whl`, `dist/ltcai-13.7.2.tar.gz`, `ltcai-13.7.2.tgz`, `dist/ltcai-13.7.2.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.7.2_aarch64.dmg`.

## v13.7.1 — Living Synthesis (2026-11-24)

Removed all remaining legacy `forward()` fallbacks and dead compatibility shims across `lattice-ingest`, `lattice-platform`, and `lattice-retrieval` (returning HTTP `503` consistently when `GraphWriter` is unwired), added native `source: "git"` and unwired-`GraphWriter` 503 integration tests in `local_files_replay.rs`, and pruned pre-`13.7.0` review/plan/legacy docs while preserving all benchmark documents.

Release notes: [docs/releases/RELEASE_NOTES_v13.7.1.md](docs/releases/RELEASE_NOTES_v13.7.1.md).

Build artifacts: `dist/ltcai-13.7.1-py3-none-any.whl`, `dist/ltcai-13.7.1.tar.gz`, `ltcai-13.7.1.tgz`, `dist/ltcai-13.7.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.7.1_aarch64.dmg`.

## v13.7.0 — Living Synthesis (2026-11-24)

Implemented native Rust `GraphWriter` ingestion for Obsidian vaults (`[[wikilink]]` `LINKS_TO` edges) and `notion`/`git`/`mail` interop bridges in `lattice-ingest`, migrated `vite.config.ts`/`vitest.config.ts` to native ESM `.mts` (zero Vite 8 `configLoader: 'native'` warnings), pruned pre-`v13.0.0` release notes (`v13.0.0+` floor), and modernized `ARCHITECTURE.md` and `docs/ko/ARCHITECTURE.md` to `13.7.0`.

Release notes: [docs/releases/RELEASE_NOTES_v13.7.0.md](docs/releases/RELEASE_NOTES_v13.7.0.md).

Build artifacts: `dist/ltcai-13.7.0-py3-none-any.whl`, `dist/ltcai-13.7.0.tar.gz`, `ltcai-13.7.0.tgz`, `dist/ltcai-13.7.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.7.0_aarch64.dmg`.

## v13.6.0 — Living Synthesis (2026-11-24)

Replaced `openapi-typescript@7.13.0` and the `openapi-ts5` alias with a zero-dependency native TypeScript 7 (`tsgo`) OpenAPI declaration generator (`scripts/generate_openapi_types.mjs`), removing all TypeScript 5 packages from `package-lock.json`, and split the five monolithic `tests/unit/test_cov_p1b_remaining*.py` coverage bundles into nine focused domain unit test modules backed by `tests/unit/_runtime_test_fakes.py`.

Release notes: [docs/releases/RELEASE_NOTES_v13.6.0.md](docs/releases/RELEASE_NOTES_v13.6.0.md).

Build artifacts: `dist/ltcai-13.6.0-py3-none-any.whl`, `dist/ltcai-13.6.0.tar.gz`, `ltcai-13.6.0.tgz`, `dist/ltcai-13.6.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.6.0_aarch64.dmg`.

## v13.5.0 — Living Synthesis (2026-11-24)

Cross-platform one-click engine installation and **Qwen3.8 27B 4-bit** setup across **macOS** (`omlx` Homebrew + zero-Homebrew universal2 wheel fallback, `local_mlx`), **Windows** (`winget` Ollama / llama.cpp / LM Studio + `pip` `llama-cpp-python[server]` fallback), and **Linux** (Ollama official install script + `pip` / `vllm`), live available-RAM pressure tuning (`host_available_ram_gb`, `omlx_serve_args`, `llamacpp_serve_args`), workspace upgrade to **TypeScript 7.0.2 (`tsgo`)** with `@babel/parser` i18n AST checking, and modular `engine_adapters.py` / `model_loading.py` refactoring with dead-code and obsolete-test removal.

Release notes: [docs/releases/RELEASE_NOTES_v13.5.0.md](docs/releases/RELEASE_NOTES_v13.5.0.md).

Build artifacts: `dist/ltcai-13.5.0-py3-none-any.whl`, `dist/ltcai-13.5.0.tar.gz`, `ltcai-13.5.0.tgz`, `dist/ltcai-13.5.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.5.0_aarch64.dmg`.

## v13.4.2 — Living Synthesis (2026-11-24)

Added **oMLX (`jundot/omlx`)** engine integration with hardware-tuned tiered RAM/SSD KV caching (`--memory-guard balanced`, `--hot-cache-max-size`, `--paged-ssd-cache-dir`, `--max-concurrent-requests 2`, `--initial-cache-blocks 128`) and elevated **`mlx-community/Qwen3.8-27B-4bit`** to recommended & downloadable status on 32GB+ Apple Silicon Macs (`recommended_ram_gb=32.0`).

Release notes: [docs/releases/RELEASE_NOTES_v13.4.2.md](docs/releases/RELEASE_NOTES_v13.4.2.md).

Build artifacts: `dist/ltcai-13.4.2-py3-none-any.whl`, `dist/ltcai-13.4.2.tar.gz`, `ltcai-13.4.2.tgz`, `dist/ltcai-13.4.2.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.4.2_aarch64.dmg`.

## v13.4.1 — Living Synthesis (2026-11-23)

Dependency compatibility & maintenance release resolving Dependabot PRs `#58`, `#60`, and `#61` across the full stack:
- **Frontend (`npm` / TypeScript 7.0.2 / Vitest 5.1.1):** Added `typescript` override for `openapi-typescript@7.13.0` peer resolution, updated `tsconfig.json` for TS 7 (`paths` without `baseUrl`) and `frontend/src/vite-env.d.ts` (`vite/client` side-effect CSS types), and preserved 100% Vitest branch/line/function/statement coverage across all 111 test files.
- **Rust Workspace (`rust/` & `src-tauri/`):** Migrated to `sha2` 0.11 / `digest` 0.11 (`hex_lower` / `sha256_text`), `rusqlite` 0.43 (`i64` `ToSql` bindings), `fancy-regex` 0.20 (`Captures<'_, str>`), `axum` 0.8 (native async `FromRequestParts`), `scrypt` 0.12 (3-arg `Params::new`), `zip` 9 (`ZipFile<'_, R>`, `Result<Cow<'_, str>, ZipError>`, `SimpleFileOptions`), `reqwest` 0.13, and `tauri` 2.11.6.

Release notes: [docs/releases/RELEASE_NOTES_v13.4.1.md](docs/releases/RELEASE_NOTES_v13.4.1.md).

Build artifacts: `dist/ltcai-13.4.1-py3-none-any.whl`, `dist/ltcai-13.4.1.tar.gz`, `ltcai-13.4.1.tgz`, `dist/ltcai-13.4.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.4.1_aarch64.dmg`.

## v13.4.0 — Living Synthesis (2026-11-20)

Universal adaptive execution release uniting the **model-agnostic Universal Adaptive Agent Harness (`rust/lattice-agent/src/kernel/{probe.rs,agentloop/,transcript/,parse/}`) with zero per-model code branches**, **modular native web fetching & Computer Use bridge parity (`rust/lattice-agent/src/tools/web/`, `latticeai/tools/{web.py,computer.py}`)**, **a reproducible 25-task live empirical benchmark on `Qwen2.5-0.5B-Instruct-Q4_K_M` lifting overall pass rate from `28.0%` raw (`24.0%` standard loop) to `84.0%` (`+56.0 pp` / `+200.0%` relative gain)**, and **100% EN <-> KO bidirectional GitHub Markdown parity (`npm run docs:check-languages`)**.

- **Universal Adaptive Agent Harness:** Added 3-turn runtime micro-probing (`probe.rs`), observation-first tool ranking (`ranking.rs`) and bilingual domain classification (`domain.rs`), deterministic UI bounding-box center resolution (`ui_resolve.rs` -> `100.0%` Computer Use), malformed-JSON repair and ChatML completion prefill (`repair.rs`, `action_salvage_text.rs`), and active vs. superseded evidence separation (`rag_grounding.rs`, `summaries.rs` -> `100.0%` RAG Grounding).
- **25-task live benchmark & showcase report:** Orchestrated `rust/lattice-host/examples/harness_bench.rs` via `scripts/benchmark_adaptive_harness.py` against local `llama-server`, achieving **80.0% Tool Calling** (`+60.0 pp`), **80.0% Web Handling** (`+80.0 pp`), **100.0% Computer Use** (`+100.0 pp`), **60.0% Answer Quality** (`+40.0 pp` vs standard), and **100.0% RAG Grounding** (`+40.0 pp` vs raw / `+80.0 pp` vs standard), while reducing average task latency by **63.3%** vs standard loop.
- **100% bilingual documentation parity:** Completed pure-Korean mirrors across root, crate, GitHub, and benchmark docs (`docs/ko/**`) with verified bidirectional language switcher badges.

Release notes: [docs/releases/RELEASE_NOTES_v13.4.0.md](docs/releases/RELEASE_NOTES_v13.4.0.md). Benchmark: [docs/ADAPTIVE_HARNESS_BENCHMARK.md](docs/ADAPTIVE_HARNESS_BENCHMARK.md).

Build artifacts: `dist/ltcai-13.4.0-py3-none-any.whl`, `dist/ltcai-13.4.0.tar.gz`, `ltcai-13.4.0.tgz`, `dist/ltcai-13.4.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.4.0_aarch64.dmg`.

## v13.3.1 — Living Synthesis (2026-11-19)

Polish and completeness release uniting **two-phase async incremental chunk synchronization for semantic embedding contracts (`plan_incremental_sync` + async `/worker/embed` + `commit_incremental_sync`, `watch_deliver.rs`)**, **`AnswerProof.tsx` claim verification telemetry (`claim_verification`) and `BrainIntelligencePanel.tsx` entity resolution & temporal timeline summary cards (full Korean/English i18n at 100% Vitest coverage)**, and **weekly full-stack Dependabot monitoring (`.github/dependabot.yml`)**.

- **Two-phase async semantic incremental sync:** Split `incremental_sync.rs` into `plan_incremental_sync` and `commit_incremental_sync` and extracted `watch_deliver.rs`, so both local hash and semantic embedding contracts re-embed only modified chunks asynchronously via `/worker/embed` while reusing unchanged chunk vectors (verified end to end in `vault_watch_bridge.rs`).
- **Claim verification, entity resolution & temporal timeline UI:** Added verified-claim rate, citation accuracy, numeric/polarity mismatch, superseded-source citation, and abstention-recommendation badges to `AnswerProof.tsx`, and wired `entity_resolution` (scanned, clusters, candidates/`SAME_AS` links) and `temporal_timeline` (active, historical, not-yet-valid facts, conflict alerts) summary cards into `BrainIntelligencePanel.tsx` with complete Korean/English localization and 100% Vitest coverage.
- **Automated supply-chain monitoring:** Added `.github/dependabot.yml` for weekly dependency security checks across Python (`pip`), Node (`npm`, `vscode-extension`), Rust (`rust`, `src-tauri`), and GitHub Actions.

Release notes: [docs/releases/RELEASE_NOTES_v13.3.1.md](docs/releases/RELEASE_NOTES_v13.3.1.md).

Build artifacts: `dist/ltcai-13.3.1-py3-none-any.whl`, `dist/ltcai-13.3.1.tar.gz`, `ltcai-13.3.1.tgz`, `dist/ltcai-13.3.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.3.1_aarch64.dmg`.

## v13.3.0 — Living Synthesis (2026-11-19)

Production wiring and hardening release integrating **live production wiring of core v13.2.0 engines (`post_idempotent_compute`, `verify_grounding_and_abstention`, `entity_resolution` & `temporal`, `DebouncedWatchEngine` & `sync_document_incremental`, `DurableWorkflowStore`)**, **`worker_resilience.py` concurrency/cancellation/streaming-timeout hardening and `ingest.rs` temp-file collision & overlay-error exposure**, and **zero non-test `.unwrap()` calls across the Rust workspace, unification of 7 duplicated `unsafe libc` time blocks into `clock.rs`, and zero handwritten production files exceeding 800 lines across the stack (maintaining 100% Vitest coverage)**.

- **Core Brain & workflow engines wired to live paths:** Connected `WorkerSeamClient::post_idempotent_compute` (`/worker/{parse,extract,embed,render/*}` and single-attempt coalescing in `query_embed.rs`), `claim_verification` telemetry inside `assess_answer_grounding` (`helpers.rs`), `entity_resolution` & `temporal_timeline` inside `BrainIntelligenceService::consolidate` (`consistency.rs`), non-blocking `DebouncedWatchEngine` + `sync_document_incremental` (`watch_bridge.rs`), and atomic `DurableWorkflowStore` checkpoints (`executor.rs`) directly to live traffic paths.
- **Worker resilience & ingest safety hardening:** Added structured `504`/`503` responses for coalesced waiters in `worker_resilience.py`, included response-body streaming inside the unary timeout, released `_inflight` immediately on `CancelledError` with regression tests, and introduced atomic-counter temp filenames and `structure_overlay_warning` surfacing in `local_files_api/ingest.rs`.
- **Safety & modularization sweep:** Removed the final 9 non-test `.unwrap()` calls in `rust/lattice-platform/src/` (0 non-test `.unwrap()` workspace-wide), consolidated 7 duplicated `unsafe libc` local-time blocks into a single safe API in `rust/lattice-core/src/graph_write/clock.rs` (dropping unused `libc` from `lattice-retrieval`), and split `provider.rs`, `intents.rs`, `helpers.rs`, and `extraction.py` so zero handwritten production files exceed 800 lines.

Release notes: [docs/releases/RELEASE_NOTES_v13.3.0.md](docs/releases/RELEASE_NOTES_v13.3.0.md).

Build artifacts: `dist/ltcai-13.3.0-py3-none-any.whl`, `dist/ltcai-13.3.0.tar.gz`, `ltcai-13.3.0.tgz`, `dist/ltcai-13.3.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.3.0_aarch64.dmg`.

## v13.2.1 — Living Synthesis (2026-11-19)

Maintenance and architecture-cleanup release delivering **full-stack modularization refactoring (`lattice-auth`, `lattice-core`, `lattice-ingest`, `lattice-retrieval`, `lattice-agent`, `lattice-platform`, `lattice-host`, `model_capability_registry.py`, `worker_compute.py`, `brainData.ts`)**, **removal of unused dead code and retired legacy layers across Rust, Python, and Frontend (maintaining 100% Vitest coverage)**, and **Ubuntu `t64` visual-regression CI mirror failover hardening**.

- **Cross-crate Rust modularization:** Split large files into cohesive submodules across `lattice-agent` (`guided/suggestions.rs`, `proposals_store.rs`, `action_salvage.rs`, `catalog_args.rs`, `tests_governance.rs`), `lattice-platform` (`run_handlers.rs`, `probe_sysinfo.rs`, `handlers_orgs.rs`, `handlers_snapshots.rs`, `share_bundle.rs`, `network_boundary_stores.rs`, `executor_steps.rs`, `mcp_streamable.rs`), `lattice-host` (`gateway/tests.rs`, `gateway_source_contracts.rs`), and `lattice-auth`, `lattice-core`, `lattice-ingest`, and `lattice-retrieval`.
- **Python & Frontend modularization and dead-code removal:** Split `model_capability_registry.py` (`model_capability_types.py`, `model_capability_catalog.py`), `worker_compute.py` (`worker_compute_render.py`), and `brainData.ts` (`brainDataReaders.ts`, `brainDataReadiness.ts`), and removed unreferenced helpers and legacy orbital Brain layers (`BrainGraphLayer`, `BrainMemoryLayer`, `BrainRelationshipLayer`, `graphLayout`, etc.) while keeping 100% Vitest coverage.
- **Visual-regression CI resilience:** Consolidated Ubuntu `t64` package discovery into a single pass with a `15s` mirror timeout and automatic `mirrors.ubuntu.com` failover.

Release notes: [docs/releases/RELEASE_NOTES_v13.2.1.md](docs/releases/RELEASE_NOTES_v13.2.1.md).

Build artifacts: `dist/ltcai-13.2.1-py3-none-any.whl`, `dist/ltcai-13.2.1.tar.gz`, `ltcai-13.2.1.tgz`, `dist/ltcai-13.2.1.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.2.1_aarch64.dmg`.

## v13.2.0 — Living Synthesis (2026-11-19)

Roadmap completion release integrating **bi-temporal Knowledge Graph queries and non-destructive Korean/English entity resolution (`temporal.rs`, `entity_resolution.rs`)**, **claim-level grounding verification/abstention (`grounding.rs`) and separated model-agnostic RAG evaluation (`rag_eval_grounded.rs`)**, **OS-event debounced watching, chunk-level incremental re-embedding, and table/page/OCR structure-preserving ingestion (`incremental_watch.rs`, `incremental_sync.rs`, `document_structure.rs`)**, **a durable DAG agent workflow engine with atomic checkpoints, idempotency ledger, approval-across-restart recovery, and rollback (`kernel/workflow.rs`)**, and **worker idempotent retry/timeout isolation (`worker.rs`, `worker_resilience.py`), cloud secret-file blocking (`boundary.rs`), honest graph status probes (`onedoor.rs`, `audit.rs`), and the Section 16 end-to-end verification suite (`roadmap_section16_suite.rs`)**.

- **Bi-temporal knowledge evolution, entity resolution & grounded RAG:** `temporal.rs` and `entity_resolution.rs` provide point-in-time valid-time (`valid_from`..`valid_until`) and transaction-time queries alongside reversible `SAME_AS` Korean/English alias consolidation; `grounding.rs` and `rag_eval_grounded.rs` enforce claim-level numeric/polarity/superseded-leak checks, automatic abstention on insufficient evidence, and local/cloud model-swap invariance.
- **Event-driven incremental sync, multimodal structure ingestion & durable DAG workflows:** `incremental_watch.rs`, `incremental_sync.rs`, and `document_structure.rs` implement debounced watching, changed-chunk-only re-embedding, and table (`table_structured`), page, caption, and OCR preservation; `kernel/workflow.rs` provides per-step checkpoints, SHA-256 idempotency ledger replay, constant-time approval-token restart recovery, pre-mutation file snapshot rollback, and `USED_BY_AGENT`/`GENERATED_BY` provenance edges.
- **Worker resilience, cloud secret boundary, honest telemetry & Section 16 suite:** Completed `WorkerSeamClient::post_idempotent_json` + `worker_resilience.py` idempotent retry and timeout isolation, `.env`/private-key cloud egress blocking (`boundary.rs`), separated `empty`/`ok`/`unavailable` graph status probes (`onedoor.rs`, `audit.rs`), and full verification across `roadmap_section16_suite.rs` (16.1 separated RAG, 16.2 Jan→Mar→May temporal evolution, 16.3 cloud boundary, 16.4 fault/interrupted-index/approval-restart recovery).

Release notes: [docs/releases/RELEASE_NOTES_v13.2.0.md](docs/releases/RELEASE_NOTES_v13.2.0.md).

Build artifacts: `dist/ltcai-13.2.0-py3-none-any.whl`, `dist/ltcai-13.2.0.tar.gz`, `ltcai-13.2.0.tgz`, `dist/ltcai-13.2.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.2.0_aarch64.dmg`.

## v13.1.0 — Living Synthesis (2026-11-18)

Major user-facing upgrade integrating **the interactive Knowledge Graph inspector, 2-Hop neighborhood reasoning synthesis (`neighborhood_synthesis.rs`, `GraphNodeInspector.tsx`, `MultiHopSynthesisView.tsx`), and one-click contradiction resolution (`ContradictionInspector.tsx`)**, **one-click chat promotion (`Save to Brain`), inline staged change-proposal diff/approval (`InlineStagedProposals.tsx`), live agent tool indicators, and source-modal graph jumps (`AnswerProof.tsx`)**, and **embedding backlog progress bars with immediate indexing (`POST /api/index/drain`), `stale_embedder` preservation (`health.rs`), model download byte progress and cooperative cancellation (`InstallScreen.tsx`, `ModelsPanel.tsx`), `⌘K` node focus, reactive workspace cache invalidation, and leak-free Korean/English localization (100% Vitest)**.

- **Interactive Knowledge Graph & contradiction cleanup:** `/api/graph/node` (`include_reasoning=true`) synthesizes 1-hop/2-hop reasoning chains, bridge concepts, and conflicting edges in a single scoped SQLite query; `GraphNodeInspector.tsx`, `DigitalBrainExplorer.tsx`, and `ContradictionInspector.tsx` deliver neighbor pivoting, conflict filters, `/` and `Esc` shortcuts, contradiction proposal staging, and one-click resolution (`keep_old`, `replace`, `keep_both_temporal`).
- **Actionable chat & agent workspace UX:** Added one-click **Save to Brain** ingestion under chat replies, inline diff inspection and approve/reject controls immediately after agent change proposals, live active-tool labels during runs, graph navigation inside source modals, and consent-gated local original image previews.
- **Everyday usability, download cancellation & bilingual completeness:** Added `VectorFreshnessNotice` progress bars and **Index now** drain controls, `MB/GB` and filename display plus cooperative cancellation (`AbortController` + `unloadModel`) across onboarding and Model Library downloads, Command Palette knowledge-node focus and language switching, instant query invalidation on workspace switches, and full Korean/English error localization.

Release notes: [docs/releases/RELEASE_NOTES_v13.1.0.md](docs/releases/RELEASE_NOTES_v13.1.0.md).

Build artifacts: `dist/ltcai-13.1.0-py3-none-any.whl`, `dist/ltcai-13.1.0.tar.gz`, `ltcai-13.1.0.tgz`, `dist/ltcai-13.1.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.1.0_aarch64.dmg`.

## v13.0.0 — Sovereign Synthesis (2026-11-18)

Major release integrating **enforced cross-domain decoupling (`lattice_core::redact`, `lattice_agent::seam`, `domain_boundaries.rs`) and unified Rust server i18n (`lattice-auth` → `lattice-core::messages`)**, **multi-hop (2-Hop) Knowledge Graph reasoning paths, bridge concepts, and contradiction synthesis (`reasoning_paths.rs`, `MultiHopSynthesisView.tsx`)**, **single-transaction review store mutations, one-click reversible folder reorganization undo (`reversible_reorganization.rs`, `ReviewCard.tsx`), and durable conversation document sessions (`DocumentSessions::with_data_dir`)**, and **frontend API module splitting (`streaming.ts`, `transfers.ts`, 100% Vitest) plus Tauri backend modularization**.

- **Cross-domain separation & static boundary enforcement:** Unified secret redaction in `lattice_core::redact`, extracted `lattice_agent::seam::worker` so `kernel/` and `tools/` never reference the upper HTTP `surface/`, removed `modelops` → `adminops` lateral coupling, and added static layering tests in `domain_boundaries.rs`.
- **Multi-hop (2-Hop) GraphRAG reasoning synthesis:** `bm25/reasoning_paths.rs` and `fusion.rs` compute `Seed → Bridge → Target` 2-hop reasoning chains, `bridge_concepts`, and conflict/supersession edges (`CONTRADICTS`, `SUPERSEDES`), rendered directly in Brain hybrid search (`MultiHopSynthesisView.tsx`).
- **Atomic governance, reversible folder undo, session durability & modularization:** Unified review + timeline mutations in a single `WorkspaceOsStore` transaction, auto-generated reverse undo proposals on `folder_reorganization` approval with one-click UI rollback, persisted `chat_document_sessions.json` across restarts, consolidated `lattice-auth` messages (`check_server_i18n.mjs` verifying 146 Rust messages), and split `client.ts` and `src-tauri/src/backend.rs`.

Release notes: [docs/releases/RELEASE_NOTES_v13.0.0.md](docs/releases/RELEASE_NOTES_v13.0.0.md).

Build artifacts: `dist/ltcai-13.0.0-py3-none-any.whl`, `dist/ltcai-13.0.0.tar.gz`, `ltcai-13.0.0.tgz`, `dist/ltcai-13.0.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_13.0.0_aarch64.dmg`.
