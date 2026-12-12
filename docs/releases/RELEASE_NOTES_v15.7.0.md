[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.7.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.7.0.md)

# Lattice AI v15.7.0 — Verified Runtime & Studio

**Theme:** Verified Runtime & Studio · **Release date:** 2026-12-13

15.7.0 completes the M0–M5 reliability, architecture, Korean ingestion, retrieval quality, Studio UX, and inference governance milestones from [plan.md](../../plan.md): release CI now proves exact tree-SHA identity, multi-agent runs enforce caller/workspace isolation and evidence-backed verification, cloud API keys serialize through OS keychain verification and explicit opt-in file fallback, large runtime modules are split below 1,000 lines, and retrieval quality reaches 1.000 Recall@5 with bounded memory/cost governance.

## Highlights

- **Release CI & Installer Verification**: `scripts/verify_release_ci.mjs` proves exact checkout tree-SHA, PR-head/merge-base, and complete CI job attempts before tagging or CD publication; `scripts/postinstall.mjs` and `bin/ltcai.js` use a centralized 5-target matrix, signed host manifests, versioned caches, and custom-binary preservation; `.github/workflows/ci.yml` validates 52/52 workspace crate coverage via `scripts/check_rust_ci.mjs`; and `.github/workflows/dependency-audit.yml` generates CycloneDX SBOMs across Python, npm, Rust, Tauri, and VS Code extension dependencies.
- **Multi-Agent Isolation & Evidence-Backed Verification**: multi-agent runs bind verified owner/workspace scope on creation (`multi_agent_registry.rs`), re-check membership on list/detail/stop/SSE (500ms live revocation via `access_revoked`), and preserve stop handles past the 64-run cap; `multi_agent_verify.rs` distinguishes `live`, `mock`, `unavailable`, and `error` roles, restricts `role_outputs` to `mode=mock`, and requires live evidence, source citations, tool receipts, and conflict resolutions before returning `completed`.
- **Cloud Key Hardening & Runtime Architecture**: `rust/lattice-chat/src/cloud/keyref.rs` verifies keychain read-back, enforces explicit `allow_file_fallback` with Unix `0600` checks and serialized atomic writes, never carries over keys on provider/endpoint changes, and surfaces `key_storage` cleanup state without secrets; `ExecContext`/`InferencePort` injection and immutable settings are unified across `lattice-host`, `lattice-agent`, and `lattice-gateway-core`; and `servers.rs`, `runtime_api.rs`, and `orchestrator.rs` are split into focused modules.
- **Korean Ingestion, Search Quality & Inference Governance**: synthetic `.hwp`/`.hwpx` corpus and fuzz targets exercise bounds, provenance, and zero-reembed incremental recovery; `bm25/fusion.rs`, `rerank.rs`, and `grounding.rs` achieve 1.000 Recall@5 and 0.919 MRR on the 320-query suite (0 workspace leaks) alongside offline ONNX neural evaluation; Studio surfaces truncation, pending OCR, trial failures, and XLSX Evidence sheets with keyboard-only controls; and inference token/cost/KV admission + 100-cycle cancellation recovery harden long-running stability.

## Build Artifacts

- `dist/ltcai-15.7.0-py3-none-any.whl`
- `dist/ltcai-15.7.0.tar.gz`
- `ltcai-15.7.0.tgz`
- `dist/ltcai-15.7.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.7.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.7.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.7.0_x64_en-US.msi`
