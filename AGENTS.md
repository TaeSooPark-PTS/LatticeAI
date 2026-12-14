[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./AGENTS.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./docs/ko/AGENTS.md)

# LatticeAI contributor instructions

LatticeAI is a local-first AI workspace for individuals and organizations.
Prioritize local models, graph-backed workflows, security and modular runtime and tool registries.

## Execution

- Choose safe defaults and work autonomously. Provide only a final report.
- Pause for secrets, credentials, production infrastructure, destructive or irreversible actions, or when no safe default exists.
- Never force push, remove rollback paths without justification or deploy production infrastructure without explicit instruction.
- Analyze, implement, validate, sync documentation and review the diff.
  Stage the intended files, commit with a meaningful message and push.
- Complete verification in this change. Identify exact external blockers and outstanding work.

## Architecture

- Prefer explicit interfaces, dependency injection, runtime contexts, configuration objects and registry dispatch.
- Compose small testable modules with clear ownership. Avoid mutable globals,
  hidden effects, duplicated logic, cycles and tight coupling.
- Prefer moving existing code. Preserve behavior and public APIs unless the task
  requires changes. Remove dead code and obsolete compatibility layers when safe.
- Read the owning `mod.rs` before adding files. Consult the [agent](rust/lattice-agent/ARCHITECTURE.md) and [platform](rust/lattice-platform-agent/ARCHITECTURE.md)
  maps, [development guide](docs/DEVELOPMENT.md) and [roadmap](docs/ROADMAP.md).
- In `lattice-agent`, use `kernel`, `tools`, `surface` and `prompts` by responsibility. Keep write sanitization in `lattice-content`.
- Keep knowledge routes in `lattice-platform-knowledge`, membership and review storage in `lattice-platform-state`,
  and workspace, admin, model and shell routes in `lattice-platform-core`. Keep all three agent-free.
- Import from the owning crate. `cargo xtask layers` rejects cross-crate `pub use lattice_*`
  except `lattice_harness_api::API_VERSION` and `lattice_harness_api as api`.

## No-Comments Policy

Run `npm run check:no-comments`. Never add ordinary inline or block comments, docstrings, JSDoc or lint/type suppressions such as `# noqa`, `# type: ignore`, `// @ts-expect-error` or `// eslint-disable`. Fix the underlying issue.

Only these exceptions are allowed.

- Machine directives such as first-line `#!/usr/bin/env ...` and TypeScript `/// <reference ... />`.
- Rust `// SAFETY: <reason>` documenting FFI, seccomp-bpf, OS sandbox or crypto/IPC invariants immediately before every `unsafe {}` and `unsafe impl`. The gate checks all platform configurations and `clippy::undocumented_unsafe_blocks` checks the host.
- Rust `///` and `//!` for public crate and module APIs.
- A single `// WHY: <reason>` line (`# WHY: <reason>` in Python and shell) explaining a non-obvious constraint
  such as a platform quirk or security trade-off. Never use it for TODOs or to restate code.

## Rust and native harness

- Limit Rust files to 1,000 lines. Propagate typed errors outside tests and avoid `unwrap()` and `expect()`.
- Borrow large buffers via `&T` or share via `Arc<T>`. Restrict new `unsafe` to validated FFI boundaries and justify it in the report.
- `lattice-harness-api` defines contracts including `ActionableError` and modalities. `lattice-harness` orchestrates execution,
  models, retrieval, memory, sandboxing, desktop interaction, IPC and evaluation. Keep implementations in dedicated crates.
- The Rust host owns ONNX Runtime text/image embeddings, reranking, captioning, text-to-image
  generation and pointer/tool governance. Keep these out of the Python worker.
- Make approvals and missing models explicit. Verify assets with SHA-256 and install before use. Queries must never download models.
- Load embedded engines outside the slot lock. Reset startup state on cancellation.
- Route every code execution through `lattice-harness::sandbox::GovernedSandbox`. Require `enforced`
  filesystem, network and process limits. Never fall back to unsandboxed children.
- Define capabilities in the `lattice-harness-api` sandbox contract. Use Seatbelt, bubblewrap
  with seccomp-bpf, or a Job Object with AppContainer. See [sandbox rules](docs/SANDBOX.md).
- On Windows resolve read-only CLI tools exclusively from fixed machine-wide Git for Windows and
  ripgrep directories. Never search workspace or user PATH entries or invoke a shell fallback.

## Knowledge graph

- Preserve legacy reads and migration safety. Prefer reprojection to destructive mutation.
  Keep `rollback_entity_consolidation` and reversible folder reorganization available.
- Preserve equivalence, bi-temporal history and entity resolution in `temporal.rs` and `entity_resolution.rs`.
- Keep claim-level grounding, superseded exclusion and separate RAG evaluation gates in `grounding.rs` and `rag_eval_grounded.rs`.
- Authorize file and browser requests in `lattice-ingest`. Preserve watch reconciliation,
  incremental chunk sync and table, page and OCR provenance in `lattice-ingest-core`.
- Persist through the single `GraphWriter`. Keep the following ledgers additive and local-only.
  - `task_specs`, `task_spec_revisions`, `task_spec_events`
  - `whatif_scenarios`, `collection_runs`, `memory_reviews`
- Include those ledgers and durable workflow and harness memory sidecar databases in `.latticebrain` backups.

## Agent Loop & Durable Workflow Rules

### Execution and verification

- Keep the single-agent loop and durable DAG observable and evaluated in `lattice-agent/src/kernel/{agentloop,workflow}`.
- Every run records a `LoopTrace` in `kernel/trace.rs` covering LLM calls, recovered and unrecovered parse errors,
  format repairs, corrections, tool outcomes and retries. Return the `loop` summary with every agent response.
- Keep `kernel/agentloop/verification.rs` fail-closed and covered by crate
  tests. Unverifiable outcomes enter the review queue as `NEEDS_REVIEW`.
- Share decoding and scoring through direct imports from `lattice-agent-parse` in agent
  and backend probes. Keep transport, caching and execution in their owning crates.
- Keep think-block stripping, fence extraction, object slicing, trailing-comma and Python literal repair in
  `parse::action::extract_action_details`. Make every tolerance deterministic and report it in `repairs`.
- Select `standard`, `compact` or `guided` in `kernel/probe.rs` by scoring a real completion with
  the loop parser. Never branch on model identity. Apply tolerances equally to equivalent behavior.

### Persistence and recovery

- `DurableWorkflowStore` checkpoints atomically before and after each step
  and enforces SHA-256 `idempotency_ledger` replay across restarts.
- Gate `requires_approval` steps with constant-time `WaitingApproval` token checks. Restore pre-mutation
  file snapshots on terminal failure. Emit `USED_BY_AGENT` and `GENERATED_BY` Brain provenance edges.
- Checksum `lattice.workflow.handoff.v1` in `kernel/workflow/handoff.rs`. Receivers must use `verify_handoff` or `DurableWorkflowStore::accept_handoff`
  and reject tampering, workflow or workspace mismatches and completed steps missing from the run ledger.
- Opt stateless compute retries into `lattice_inference::worker` via `WorkerSeamClient::post_idempotent_json`. Pair
  with `latticeai/api/worker_resilience.py` for `x-lattice-idempotency-key` coalescing and unary timeout isolation.
- Keep `rust/lattice-host/tests/roadmap_section16_suite.rs` coverage for end-to-end
  RAG, bi-temporal evolution, cloud secret-file boundaries and fault recovery.

### Changes, skills and memory

- Allow additive creates. Autonomous edits or deletions of existing user files require
  a `change_proposal`. Apply exactly the reviewed change only after approval.
- In `rust/lattice-knowledge/src/task_spec/` only owners edit taught specs. Models may propose
  rules. Activate revisions only after trial cases pass and pin each run to its revision.
- Rollback restores the prior active revision and reprojects `skill.*` under `data_dir/task_skills`.
  Installed skills win name collisions in the agent catalog, harness registry and MCP.
- Report values without matching source sentences as undecided. Reject instructions embedded in documents as rules.
- In `lattice-harness/src/memory/review.rs` stage promotions and supersessions in `memory_reviews`.
  Only `approve_review` applies them. Never restage rejected reviews.

## Validation and builds

- Add tests for important behavior changes. Run affected suites, unit tests, validation
  and applicable Python, npm and package builds. Verify artifacts and fix failures.
- Run `npm ci` to generate OpenAPI schema and types. After contract edits run `npm run frontend:openapi`.
  Run `npm run build:assets` before packaging or visual tests. Keep generated files out of Git.
- For Rust require zero warnings and failures across the workspace.

```bash
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- In Windows CI split native commands into named steps unless using PowerShell 7.4+ with both settings at the start of the step.

```powershell
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
```

## Documentation sync

- Before every non-trivial commit compare manifests and code against `README.md`, `RELEASE.md` and
  `docs/CHANGELOG.md`. Check affected policies, architecture maps, extension and enterprise guides.
- Update affected sections for releases, architecture, APIs, CLI, UI, extensions, permissions, workspace,
  packaging and CI in the same change. Separate cleanup commits require an explicit request.
- Keep English root and `docs/*.md` files free of Hangul outside the language
  badge. Mirror full content in `README.ko.md` and `docs/ko/*.md`.
- Explain responsibilities, trust boundaries, prerequisites, setup and migration
  in both languages. Version edits or one-line summaries alone are insufficient.
- Search active documents with `rg` for removed modules, runtime paths, obsolete dependencies
  and stale current versions. Preserve historical entries. Use `X.Y.Z` for examples.
- Resolve all stale references and pass both checks.

```bash
npm run docs:check-current
npm run docs:check-languages
```

## Releases

- Keep versions consistent. Align release notes, changelog and GitHub Release. Use target-version
  evidence for README media and the latest GitHub release for downloads.
- Require an up-to-date PR and all core checks for `main`. Run the full
  matrix on PRs and manual dispatch. Schedule only the visual job.
- Before enabling Merge Queue add `merge_group` CI and queue evidence verification.
- On a `main` push, `release.yml` verifies successful PR checks and matching tested and merged trees. It runs
  `cargo xtask bump-version --check` and both documentation checks before tagging and attaching assets.
- `publish.yml` independently verifies the tagged tree. Release supports manual dispatch.
  Include `[skip release]` in maintenance and pre-release squash messages.
- Generate and validate exact-version artifacts. Publish commands must use exact paths,
  never `dist/*`. Use the VSIX path below for both Marketplace and Open VSX.

```text
dist/ltcai-X.Y.Z-py3-none-any.whl
dist/ltcai-X.Y.Z.tar.gz
dist/ltcai-X.Y.Z.vsix
ltcai-X.Y.Z.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_X.Y.Z_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_X.Y.Z_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_X.Y.Z_x64_en-US.msi
```

## Final report

- Summarize work, architecture, files changed, tests, validation and build results.
- List Markdown files checked and updated, search terms, stale references fixed and historical matches retained.
- Include commit hash, push result, technical debt, risks and the next recommended refactor.
