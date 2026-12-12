[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.6.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.6.0.md)

# Lattice AI v15.6.0 — Complete Local Studio

Release date: 2026-12-12

15.6.0 closes the gap between Lattice AI's Rust local engine and the web/desktop workbench: **Teach a Task** and **What-If** break-even authoring move into the Studio UI, the native document parser lifts its 50,000-character truncation cap and adds pure-Rust `.hwpx` and `.hwp` (5.0) support, cloud API key management moves into the Network Boundary UI backed by OS keychain storage, dead placeholder cards are retired, multi-agent runs support live local-model execution, npm installs gain SHA-256 verified binary provisioning, and desktop production builds recover cleanly from port 4825 collisions.

## Highlights

- **Web Authoring for Teach a Task & What-If**: expanded `Work → Recipes → Taught tasks` with `CreateTaskSpecForm` and `TaskSpecStudio` wired to all nine `/api/brain/task-specs/*` endpoints (draft creation with `person`/`date`/`amount`/`text` fields, field-correction rule drafting, trial execution, revision activation into `skill.*` tools, and rollback). Added `WhatIfPanel` connected to `/api/brain/whatif/compute` and `/api/brain/whatif/scenarios` for fixed-point crossover breakpoints, ranked cost comparisons, unit/currency mismatch refusal, and scenario persistence.
- **Full-Length Document Extraction & Native HWPX/HWP Support**: added `native_parse_full` / `native_parse_bytes_full` (`FULL_CONTENT_CHARS = 4,000,000`, `INPUT_LIMIT = 64 MiB`) wired into `lattice-ingest` while keeping `native_parse` frozen-parity compatible (`cells-50000.xlsx`), raised default folder-watch `DEFAULT_MAX_FILE_BYTES` from `4 MB` to `32 MB`, and implemented pure-Rust `.hwpx` (bounded ZIP + OWPML paragraphs and structured tables) and `.hwp` 5.0 (bounded OLE2/CFB + raw deflate `BodyText/Section*` + `HWPTAG_PARA_TEXT` UTF-16LE decoding).
- **Stronger Task-Spec Generalization, Prompt-Injection Defense & Live Multi-Agent**: upgraded `flag_embedded_instructions` with zero-width character stripping, fullwidth ASCII folding, and English/Korean structural override and role-hijack detectors; upgraded `draft_rule_from_correction` to generalize numeric unit normalization, ISO date formatting, honorific stripping, and owner-quoted evidence cues. Wired `multi_agent.rs` to execute live role completions through `WorkerClient::llm` when a local model is loaded (with deterministic fallback when offline or overridden), and added `evaluate_versioned_dataset_retrieval_with_embeddings` in `lattice-retrieval-eval` for honest non-hash neural embedding evaluation.
- **Cloud API Key Management UI & Cleaner Settings/Admin Modes**: added `POST /api/cloud/config` and `DELETE /api/cloud/config` in `lattice-chat` (storing API keys in the OS keychain via `KeychainSecretStore` when available, or atomic `0600` `cloud_provider.json`, with live `/models` verification and secret-free audit logs), paired with `CloudProviderConfigForm` inside `NetworkBoundaryPanel`. Retired the dead Postgres "Scale mode" card from `SettingsPanel` and the inactive "Private VPC" card from `AdminPanel`.
- **Packaging, VS Code Docs, Tauri Bounded Port Fallback & Safety Comments**: added SHA-256 verified `scripts/postinstall.mjs` (`postinstall` hook in `package.json`) for clean `npm install -g ltcai` installs, replaced outdated `pip install ltcai` guidance in `vscode-extension/README.md` and `docs/ko/VSCODE_EXTENSION.md`, allowed production Tauri builds to fall back cleanly across a bounded loopback CSP/capabilities range (`127.0.0.1:4825..=4834`) when port `4825` is occupied, and updated `scripts/check_no_comments.mjs` and `AGENTS.md` to permit `// SAFETY:` invariants and Rust `///` / `//!` doc comments on critical safety boundaries while keeping ordinary comments and linter suppressions prohibited.

## Upgrade notes

- `POST /api/cloud/config` and `DELETE /api/cloud/config` are now exposed on the Rust host and synchronized in `frontend/openapi.json` and `frontend/src/api/openapi.ts`.
- Production desktop apps still prefer `http://127.0.0.1:4825` when free, and automatically fall back within `4825..=4834` (all explicitly listed in `tauri.conf.json` CSP and `capabilities/default.json`) if another local process holds `4825`.
- Existing `.latticebrain` archives, SQLite workspaces, and frozen parse parity fixtures remain 100% compatible.

## Exact-Version Artifacts

- `dist/ltcai-15.6.0-py3-none-any.whl`
- `dist/ltcai-15.6.0.tar.gz`
- `ltcai-15.6.0.tgz`
- `dist/ltcai-15.6.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.6.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.6.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.6.0_x64_en-US.msi`
