[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](plan.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../plan.md)

# Lattice AI long-term development plan

> **Status: reference** — synced for **v16.0.0 — Spatial Intelligence Studio** (2026-12-20).

The first milestone lets people verify the program they installed and the conclusions their agents reached. The next milestones follow a Korean document from import through citations, taught rules, calculation, approval and recovery. The [Korean plan](../plan.md) includes the complete file inventory and test cases. Durations and acceptance targets are proposals. Source inspection alone does not establish the signing status of published assets, repository secret configuration or live provider behavior.

## Current implementation — 16.0.0

The Rust workspace contains 33 crates across six enforced layers with explicit ownership ([`docs/CRATE_MAP.md`](CRATE_MAP.md)): `lattice-engine` owns native model execution, `lattice-backends` owns model lifecycle, `POST /models/fit`, DFlash-2, and `MmprojCompatCache`, `lattice-harness` owns governed orchestration, `lattice-render::spatial::glb` owns pure-Rust `.glb` export, and `lattice-host::gateway::spatial` serves all 12 `/api/spatial/*` routes including governed OS-sandboxed Blender 5.3.1 `.blend` exports. For the detailed 16.0.0 3-way consensus architecture and execution ledger, see [`docs/V16_0_0_PLAN.md`](V16_0_0_PLAN.md). Existing Brain data remains on `KG_DB_FORMAT_VERSION = 5`; stores of format 4 are copied before they are upgraded. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.

The dated estimates and source measurements below are historical planning evidence. Current generated OpenAPI and Cargo metadata are authoritative.

## 1. Delivery sequence

Assume two concurrent workstreams. Start certificate procurement and evaluation runner preparation in week one. With fewer contributors, serialize the work and reduce optional scope first.

| Milestone | Time from start | Owner | Exit evidence |
|---|---|---|---|
| M0 | Weeks 1–4 | Release and runtime | Reject untested trees, unverified conclusions and unauthorized access. Demonstrate a clean CLI install for each advertised target |
| M1 | Months 2–3 | Agent and platform | Carry identity and cancellation through each model path. Require verified signatures for public installers |
| M2 | Months 4–6 | Ingestion and retrieval | Verify private documents, incremental indexing, retrieval quality and restore under interruption |
| M3 | Months 7–9 | Studio and desktop | Complete a quotation comparison with keyboard navigation and resume it after restart |
| M4 | Months 10–12 | Inference and quality | Demonstrate bounded resource use and cancellation without degrading M2 quality |
| M5 | Months 13–18 | Platform and product | Select at most one extension with measured demand and a tested reversal procedure |

Block a candidate on unverifiable artifacts, privacy failures, unapproved changes or failed restoration. Retain the previous verified release and snapshot. Record missing hardware, certificates and paid accounts as unverified dependencies.

## 2. Evidence and architecture

[Architecture](../ARCHITECTURE.md) and [feature status](../FEATURE_STATUS.md) cover 15.6.0. The [gap roadmap](ROADMAP.md) describes 15.0.0. Its worker count, PDF delegation and port assumptions are historical. Changes in `17526afd`, `b551c24b` and `367f6a36` established isolation, teaching, handoff and inference improvements. Commits `4fc93e3d` and `5605247b` corrected the nightly package selection and moved sidecar filtering inside the job. The 211-file change in `3e57ab42` includes generated bundles, native HWP/HWPX, long inputs, authoring, cloud keys, live roles, neural evaluation support, CLI hydration and desktop fallback. The checked-in OpenAPI document has 484 paths and 532 operations.

The 33 members of `rust/Cargo.toml` declare 162 internal normal dependencies. Tauri and fuzzing have separate builds. The table uses directory names under `rust/`.

| Responsibility | Members |
|---|---|
| Host and lifecycle | `lattice-host` |
| Foundations | `lattice-base`, `lattice-text`, `lattice-code-grammar` |
| Identity and policy | `lattice-auth`, `lattice-egress` |
| Ingest and graph | `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-store-api`, `lattice-graph-store` |
| Retrieval and knowledge APIs | `lattice-retrieval`, `lattice-search` |
| Conversation and output | `lattice-chat`, `lattice-render` |
| Agent and orchestration | `lattice-agent`, `lattice-harness-api`, `lattice-harness` |
| Engines and capacity | `lattice-backends`, `lattice-model-manifest`, `lattice-engine`, `lattice-sys` |
| Harness implementations | `lattice-rag`, `lattice-sandbox`, `lattice-computer`, `lattice-control-core`, `lattice-desktop-macos`, `lattice-ipc`, `lattice-ipc-proto` |
| Product surfaces | `lattice-platform`, `lattice-platform-agent` |
| Measurement and tooling | `lattice-bench`, `lattice-xtask` |

The layer check reported zero warnings. Its longest source-weighted path runs through `lattice-harness-api → lattice-base → lattice-knowledge → lattice-search → lattice-platform-agent → lattice-host`. Measure compilation time separately. Keep assembly in the host and provider policy out of the base crate.

## 3. M0 pull requests

1. **Release evidence.** `scripts/verify_release_ci.mjs` accepts successful SHA or associated PR head runs without comparing trees or parsing the manual flag. Separate lookup from evaluation. Bind repository, workflow, latest attempt, complete job matrix, merged PR, checked-out tree and target tree. Accept manual evidence only with the flag and exact main SHA. Validate before tagging in `.github/workflows/release.yml` and again in `.github/workflows/publish.yml`. Test matching squash trees, divergent trees, partial runs, stale attempts and unavailable evidence.
2. **CLI installation.** `scripts/postinstall.mjs` requests standalone hosts for macOS arm64/x64, Linux x64/arm64 and Windows x64. The seven package and installer outputs in the release workflow do not cover those host files. Drive builds and installation from one supported-target list. Sign the digest manifest, validate versions and cache contents, retain user overrides and test the real tgz against staged assets in an empty home outside the checkout. Cover offline, corrupt, unsupported and upgrade cases in `tests/ltcai-launcher.test.cjs`.
3. **Run isolation.** In `rust/lattice-platform-agent/src/toolsurface/agents/multi_agent.rs`, bind the 64-entry in-memory registry to verified owner and workspace. Test creation, listing, detail, stop, SSE, membership revocation and eviction of completed runs through the host. Keep active runs cancellable.
4. **Verifier semantics.** The role adapter can assign Verified for nonempty text and deterministic fallback. Require evidence for each claim and conflict. Distinguish real, simulated, unavailable, cancelled and failed execution. Restrict overrides to test or simulation. Preserve traces and use NeedsReview for missing evidence, Rejected for explicit disproof. Require zero false successes.
5. **Secrets.** In `rust/lattice-chat/src/cloud/keyref.rs`, verify user-only permissions before writing, serialize updates, rotate references atomically and report cleanup failures. Require consent for file fallback. Prevent key reuse across destination changes. Test redaction, redirects and zero outbound requests for local-only turns.
6. **CI coverage.** Linux core and runtime nextest lists select all 33 packages. Check the union against Cargo metadata, include doctests and retain the Windows workspace run. Extend sidecar filters to gateway, supervisor, inference, caches and worker contracts. Consolidate both Dependabot workflows under the stricter eligibility policy. Never execute PR code in a privileged merge job.

## 4. M1 runtime and release controls

Inject `ExecContext` and `InferencePort` through host assembly and `WorkerClient::with_inference`. Keep the native compatibility endpoint out of Python. Preserve LoopTrace, parser-based profiles and cancellation. Compare the agent, harness and MCP catalogs using `ToolDescriptor`, retaining installed-skill precedence and read-only projections. Centralize gateway settings. Require two releases without unexpected direct calls before announcing removal of legacy inference switches.

Move discovery out of `rust/lattice-backends/src/runtime/servers.rs` (986 lines), stream formatting out of `rust/lattice-host/src/worker_gateway/runtime_api.rs` (968), and context assembly out of `rust/lattice-harness/src/orchestrator.rs` (942). Keep process ownership, authorization and budget transitions intact. Compare observable behavior before and after each move.

Consolidate DMG signing and backfill. Require Developer ID, notarization, stapling and Gatekeeper checks for public distribution. Limit ad-hoc builds to internal use. Sign Windows binaries before packaging and verify timestamped Authenticode for NSIS and MSI. Test clean install, upgrade and removal. Extend existing Python and npm SBOMs to both Cargo locks and VS Code. Bind final hashes to the tested tree. Rehearse key rotation and stop publication on revocation.

Test filesystem, network and process isolation failures under Seatbelt, bubblewrap with seccomp-bpf and Job Object with AppContainer. Preserve GovernedSandbox denial. Keep paid completions behind a separate manual budget with one synthetic prompt and no retries.

## 5. M2 evidence and recovery

Distinguish the 32,000,000-byte watch limit across 37 extensions, 64 MiB parser input, four-million-character full output and 50,000-character compatibility mode. Add synthetic HWP, HWPX and PDF cases covering sections, tables, Unicode, damage, OCR absence and truncation. Preserve source coordinates and private visibility. Test single-cell changes, restart, renames and confirmed cleanup. Route writes through GraphWriter and check temporal and entity rollback equivalence.

The release-mode nightly test used deterministic hash embeddings, ValidFrom and 40 documents with 320 queries in `datasets/rag_eval_v1.json`. For 248 answerable queries, Recall@5 was 0.985887, MRR 0.885753 and NDCG@10 0.888674. Proposed floors are 0.98, 0.88 and 0.88, with category drops capped at 0.02. Keep all 32 boundary checks leak-free and superseded exclusion at 1.0. Target contradictory-source recall of 0.93 from 0.890625 and ambiguous-query MRR of 0.80 from 0.760417.

Keep grounding and abstention separate. Add a Rust runner for the ignored neural tests in `rust/lattice-search/tests/neural_rag_eval.rs`. Generate inputs, embeddings, candidates and reranking scores with preinstalled, verified ONNX assets. Collect 14 valid runs per setup before defining model-specific gates. Build incompatible indexes alongside the old ones and preserve keyword fallback.

Interrupt durable runs around approvals and checkpoints. Verify ledger replay, receipts, handoff integrity, snapshots and provenance. Restore encrypted archives into clean profiles, compare graph, sidecar and ledger ownership and counts, and test rollback on corruption. Rejected memories must stay rejected.

## 6. M3 user journey

Use two synthetic quotations, one private, and a correction PDF. In Studio, connect import progress to table or page citations, owner corrections, revision trials, exact-decimal what-if analysis, Evidence sheet export and approval-aware recovery. Test missing evidence, mixed currencies, revoked access and late responses after workspace changes. Keep initial JS within 150 KiB gzip against a measured 134.2 KiB.

Compare `src-tauri/src/topology.rs`, CSP and capabilities for ports 4825 through 4834. Test exhaustion and bind races. Expose the selected address. Confirm destination changes in VS Code and request only the chosen browser origin. Test revocation and approval cache clearing. Compare CLI and MCP scope decisions. Target eight of ten new users opening evidence within five minutes and nine of ten returning users resuming work. Test keyboard-only use, screen readers, both languages and 200% zoom.

## 7. M4 operating limits

Keep the six-route MLX contract and zero-worker mode. Bound the stream queue in `latticeai/worker_app.py` with producer backpressure and cancellation. Check isolation of prompt and vision caches, memory reclamation, sidecar protocol errors and native FFI lifetimes. Compare cold and warm runs separately across Apple Silicon, Linux CPU and Windows x64 with at least 30 samples per condition. Revert optimizations after two confirmed regressions above 10% in p95 time to first token or peak RSS. Require zero leaked processes or locked slots after 100 cancellations and an eight-hour soak test.

## 8. M5 demand-driven options

- Require two organizations with reproduced multi-node constraints before testing PostgreSQL. The manual workflow checks consent and dry runs in Rust. Verify copied data, access and recovery while SQLite remains authoritative.
- Extend native pointer support only with equivalent approval, privacy, revocation and immediate stop tests on dedicated hardware.
- Test disk-based int8 at 100,000 and one million vectors only under measured pressure. Require at least 25% lower RSS, Recall@10 loss at most 0.01 and p95 latency growth at most 10%. Keep old snapshots available.

If none qualify, prioritize conflicting-source retrieval and cancellation reliability.

## 9. Acceptance and review

Use the [root plan](../plan.md) for reproducible checks. Run the full workspace, Tauri, Python, frontend and extension matrix on integrated candidates. Keep release documentation and both languages synchronized. Replace obsolete tooling references with the active `cargo xtask bump-version --check` command. Track evidence, failures, recovery time and ownership quarterly. Close roadmap items only after code and tests land. Begin with the divergent-tree release test.
