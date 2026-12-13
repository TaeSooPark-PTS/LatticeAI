[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./AGENTS.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./docs/ko/AGENTS.md)

# LatticeAI Project AGENTS.md

Current release: **15.8.0 — Verified Runtime & Studio**.

This file is part of the release documentation gate
(`scripts/check_current_release_docs.mjs`): the current-release marker above
must be updated in the same commit as any version bump, so AGENTS.md can no
longer drift behind a release after the fact.

## Project Mission

LatticeAI is a local-first AI workspace platform.

Primary goals:

- Local LLM first
- Knowledge Graph driven workflows
- Agent Runtime architecture
- Tool Registry architecture
- Personal Workspace
- Organization Workspace
- Security-first design
- Maintainable modular architecture

---

## Preferred Refactoring Order

When architectural debt exists, prioritize:

1. AgentRuntime extraction
2. ToolRegistry separation
3. Config centralization
4. Server decomposition
5. Knowledge Graph stabilization
6. Documentation synchronization
7. UI and feature enhancements

---

## User Working Style

The user prefers autonomous execution.

Default behavior:

- Make reasonable decisions without asking
- Continue through implementation, testing, build, documentation sync, review, commit, push, tagging, GitHub Release, and CD publication
- Avoid presenting multiple options when a safe default exists
- Avoid asking for permission for routine engineering work
- Prefer action over discussion
- Prefer implementation over planning
- Prefer completing the task over reporting progress
- Provide final report only

Only interrupt for:

- Secrets
- Credentials
- Production service infrastructure deployment
- Force push
- Destructive actions
- Irreversible operations
- No safe default exists

---

## Execution Workflow

Default workflow:

1. Analyze
2. Design
3. Implement
4. Test
5. Build
6. Documentation Sync
7. Review
8. Commit
9. Push
10. Final report only

A task is not complete until implementation, tests, build validation, documentation sync when relevant, commit, and push are done.

---

## Architecture Rules

Prefer:

- Dependency injection
- Explicit interfaces
- Small focused modules
- Runtime context objects
- Registry-based dispatch
- Configuration objects
- Composition over global state
- Testable boundaries

Avoid:

- Global mutable state
- Large monolithic files
- Hidden side effects
- Duplicate business logic
- Circular dependencies
- Tight coupling

---

## Refactoring Rules

When refactoring:

- Prefer moving code over rewriting code
- Preserve behavior unless explicitly changing behavior
- Preserve public APIs whenever practical
- Remove dead code when safe
- Remove obsolete compatibility layers when no longer needed
- Leave the codebase cleaner than it was found

---

## No-Comments Policy

- Never write ordinary inline comments, block comments, docstrings, JSDoc, or linter/type-checker suppressions (such as `# noqa`, `# type: ignore`, `// @ts-expect-error`, or `// eslint-disable`) in source code. Always fix the underlying code instead.
- Permitted exceptions enforced by `npm run check:no-comments`:
  - Machine-parsed OS/compiler directives (line-1 shebangs `#!/usr/bin/env ...` and TypeScript `/// <reference ... />`).
  - Rust `// SAFETY: <reason>` invariant comments directly documenting `unsafe` FFI, `seccomp-bpf`, OS sandbox, and crypto/IPC boundaries. Every `unsafe {}` block and `unsafe impl` must carry one: the gate checks this on every platform's `cfg` code, and `clippy::undocumented_unsafe_blocks` checks it for the host target.
  - Rust `///` and `//!` doc comments documenting public crate/module APIs.
  - A single-line `// WHY: <reason>` (or `# WHY: <reason>` in Python and shell) rationale comment that records a non-obvious constraint the code cannot express, such as a platform quirk or a security trade-off. It explains why, never what. Do not use it for TODOs or to restate the code.

---

## Rust Core Standards

- Run `cargo check --workspace --all-targets`, `cargo clippy --workspace --all-targets -- -D warnings`, and workspace tests with zero warnings and no failures. Source files must have no comments and stay within the 1,000-line limit.
- In non-test Rust, propagate typed errors rather than calling `unwrap()` or `expect()`. Restrict new `unsafe` to FFI, validate its boundary, and explain the necessity in the final report.
- Borrow large buffers with `&T` or share ownership with `Arc<T>` instead of cloning them.
- Zero Deferral: finish the work and verification in this change; if an external blocker prevents that, report the exact blocker rather than treating the work as complete.

### Native harness boundaries

`lattice-harness-api` defines contracts (including `ActionableError` and modality types) and `lattice-harness` orchestrates the eight pillars: execution, model backends, retrieval, memory, sandboxing, desktop interaction, IPC, and evaluation. Dedicated backend, RAG, memory, sandbox, computer, and IPC crates implement these boundaries. The Rust host owns ONNX Runtime text/image embedding, reranking, image captioning, and text-to-image generation; the Python worker no longer owns those operations or pointer and tool governance paths. Keep approval and missing-model behavior explicit; model assets must be verified with SHA-256 and installed before use, never fetched by a query.

Every code-execution path goes through `lattice-harness::sandbox::GovernedSandbox`, which refuses runs whose filesystem, network, or process-limit isolation is not `enforced` by the platform executor (Seatbelt, bubblewrap plus seccomp-bpf, or a Job Object plus AppContainer). New isolation capabilities must be expressed in the `lattice-harness-api` `sandbox` contract, not decided inside a backend. Never add a path that runs a child unsandboxed when a backend is unavailable. Embedded engine loads must not hold the slot lock while loading, and must reset their starting state on cancellation. See [docs/SANDBOX.md](docs/SANDBOX.md).

On Windows, read-only CLI tools resolve only from the fixed machine-wide Git for Windows and ripgrep install directories; never add workspace or user PATH entries or fall back to a shell.

## Knowledge Graph Rules

Knowledge Graph changes must:

- Preserve legacy compatibility
- Avoid destructive migrations
- Prefer reprojection over mutation
- Keep rollback paths available (`rollback_entity_consolidation`, reversible folder reorganization)
- Maintain equivalence and bi-temporal / entity-resolution invariants (`rust/lattice-core/src/{temporal.rs,entity_resolution.rs}`)
- Preserve claim-level grounding, superseded exclusion, and separated RAG evaluation gates (`rust/lattice-retrieval-engine/src/grounding.rs`, `rust/lattice-retrieval-eval/src/rag_eval_grounded.rs`)
- Keep file and browser request authorization in `lattice-ingest`. Preserve watch reconciliation, chunk-level incremental sync, and table, page, and OCR provenance in `rust/lattice-ingest-core/src/{incremental_watch.rs,incremental_sync/,document_structure.rs}`. Persist through the existing `GraphWriter`.
- Preserve read compatibility
- Preserve migration safety
- Preserve single-writer `GraphWriter` guarantees (`rust/lattice-core/src/graph_write/`)
- Keep new ledgers additive and local-only (`task_specs`, `task_spec_revisions`, `task_spec_events`, `whatif_scenarios`, `collection_runs`, `memory_reviews`), and keep them and the durable-workflow and harness-memory sidecar databases inside `.latticebrain` backups

---

## Agent Loop & Durable Workflow Rules

The Rust single-agent loop (`rust/lattice-agent/src/kernel/agentloop/`) and durable DAG workflow engine (`rust/lattice-agent/src/kernel/workflow/`) are observable and
evaluated; changes to them must keep these invariants:

- Every run carries a `LoopTrace` (`rust/lattice-agent/src/kernel/trace.rs`): llm
  calls, parse errors (recovered or not), format repairs, corrections, tool
  outcomes, retries. The API returns `loop` (trace summary) with each agent
  response — do not remove or bypass it.
- Durable multi-step workflows (`DurableWorkflowStore` in `rust/lattice-agent/src/kernel/workflow/`)
  checkpoint atomically before and after every step, enforce SHA-256
  `idempotency_ledger` replay across restarts, gate `requires_approval` steps
  behind constant-time `WaitingApproval` tokens, restore pre-mutation file
  snapshots on terminal failure, and emit `USED_BY_AGENT` / `GENERATED_BY`
  Brain provenance edges.
- Stateless worker compute retries opt into `WorkerSeamClient::post_idempotent_json`
  (`rust/lattice-inference/src/worker.rs`, imported directly as `lattice_inference::worker`) paired with `latticeai/api/worker_resilience.py`
  (`x-lattice-idempotency-key` coalescing + unary timeout isolation), while
  `rust/lattice-host/tests/roadmap_section16_suite.rs` locks Section 16.1–16.4
  end-to-end RAG, bi-temporal evolution, cloud secret-file boundary, and fault
  recovery invariants.
- Weak-model tolerance lives in `lattice-agent-parse::parse::action::extract_action_details`: think-block strip,
  fence extraction, object slicing, trailing-comma repair, python-literal
  repair. New tolerances must be deterministic and reported in `repairs`.
- The loop verifier fails closed: an outcome that cannot be verified resolves
  to `NEEDS_REVIEW` and enters the review queue rather than being reported as
  success. It lives in `lattice-agent`
  (`kernel/agentloop/verification.rs`), and its verdicts are covered by that
  crate's own tests.
  There is **no** `scripts/agent_eval.py` — the scripted-model harness stopped
  being a CI gate and was deleted in 11.8.0 rather than left as a script that
  looked like one.
- Since 12.0.0 the two largest crates are grouped by purpose, and a change
  belongs in the group that names its subject: `lattice-agent` is
  `kernel` / `tools` / `surface` / `prompts` (write sanitizing lives in the
  `lattice-content` crate), and
  `lattice-platform` is `workspaceos` / `toolsurface` / `governance` /
  `adminops` / `knowledge` / `modelops` / `shell`. Read the group's `mod.rs`
  before adding a file — it states what belongs there and what must never.
  The host mounts knowledge routes from `lattice-platform-knowledge`. Keep
  workspace membership and review storage in `lattice-platform-state`.
  `lattice-platform-core` owns workspace, admin, model and shell routes;
  callers import it directly. All three crates are agent-free.
  Cross-crate `pub use lattice_*` re-exports are retired: import from the
  owning crate. `cargo xtask layers` fails on a new one; only
  `lattice_harness_api::API_VERSION` and `lattice_harness_api as api` stay.

  The crate maps are `rust/lattice-agent/ARCHITECTURE.md` and
  `rust/lattice-platform/ARCHITECTURE.md`; the contributor path is
  `docs/DEVELOPMENT.md` and open gaps live in `docs/ROADMAP.md`.
- The agent and backend probes share the decoder and score functions in `lattice-agent-parse`. Callers import `lattice_agent_parse` directly. Keep transport, caching and execution in their owning crates.
- The agent profile (`standard` / `compact` / `guided`) is **measured** by
  `kernel/probe.rs`, not inferred from a model name. Do not add a per-model
  branch anywhere in the loop: a new tolerance must work for any model that
  behaves the same way, and the dial that selects it must be decided by the
  loop's own parser scoring a real completion.
- Change governance is proposal-first (`lattice-agent` kernel +
  `lattice-platform` change proposals): additive creates run with
  minimal friction; mutations/deletions of existing files are staged as
  review proposals (source `change_proposal`) and applied exactly as
  reviewed, only on approval. Never let an autonomous path mutate or delete
  existing user content directly.
- Taught task specs (`rust/lattice-core/src/task_spec/`) follow the same
  rule: only the owner edits a spec, a model may only *propose* a rule, a
  revision activates only after its trial cases pass, every run pins the
  revision it used, and rollback restores the previous active revision and
  re-projects the `skill.*` package under `data_dir/task_skills`. Field
  adjudication must refuse a value with no matching source sentence
  (report it as undecided) and must refuse instructions found inside a
  document as rules. Installed skills always win a name collision with a
  taught skill on every surface (agent catalog, harness registry, MCP).
- Harness memory consolidation (`rust/lattice-memory/src/review.rs`) never
  promotes or supersedes on its own: both are staged in `memory_reviews` and
  applied only by `approve_review`; a rejected review is never restaged.
- Model handoff (`kernel/workflow/handoff.rs`) is checksummed
  (`lattice.workflow.handoff.v1`). The receiving side must call
  `verify_handoff` / `DurableWorkflowStore::accept_handoff`, which refuse a
  tampered body, another workflow or workspace, and a run whose ledger no
  longer holds a step the handoff reports as completed.

---

## Documentation Sync Before Commit

Before every non-trivial git commit and push, perform a documentation sync.

This is mandatory for:

- Version bumps
- Release work
- Architecture changes
- API changes
- CLI changes
- UI changes
- VS Code extension changes
- Security / permission / workspace changes
- Packaging / CI / release workflow changes

### Always Check

- README.md
- RELEASE.md
- docs/CHANGELOG.md

### Check When Relevant

- AGENTS.md
- SECURITY.md
- docs/ENTERPRISE.md
- docs/EDITION_STRATEGY.md
- vscode-extension/README.md
- docs/*.md

### Version Reference Rules

Classify version references as:

1. Current release reference
2. Historical changelog / release history
3. Example placeholder

Rules:

- Current release references must match the target version.
- Historical changelog entries must not be rewritten just because they mention old versions.
- Example commands should prefer `X.Y.Z` placeholders instead of hardcoded old versions.
- Do not leave stale `Current release`, `Latest`, or `New in` sections pointing to older versions.
- Do not leave unsafe publish commands using `dist/*`.
- VSIX publish commands must use `dist/ltcai-X.Y.Z.vsix`.

### Required Documentation Checks

Run these checks before commit when documentation or release/version behavior may be affected:

```bash
grep -R "Current release" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "Latest" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "New in 1\." -n README.md RELEASE.md docs/*.md vscode-extension/README.md 2>/dev/null || true
grep -R "dist/\*" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "ovsx publish ltcai-" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "ltcai-[0-9]\+\.[0-9]\+\.[0-9]\+\.vsix" -n README.md RELEASE.md docs/*.md vscode-extension/README.md 2>/dev/null || true
```

If the release target is known, also check for stale current references to prior versions.

### Documentation Update Policy

Every release or architecture change must update the actual body of the affected documentation in both English and Korean mirrors in the same change. Version-string-only edits and one-line summaries are forbidden as substitutes for updating the affected sections. Compare the code diff and manifests against the README, release notes, changelog, AGENTS, security policy, and architecture/crate maps; describe changed responsibilities, trust boundaries, prerequisites and setup or migration steps where applicable.

Before committing, run `rg` across the active English and Korean documentation for removed modules, retired runtime paths, obsolete dependencies, and prior versions presented as current. The check passes only when there are zero stale active references; preserve explicitly historical entries. Report the search terms and any historical matches you retained, and run `npm run docs:check-current` and `npm run docs:check-languages`.

Do not create a separate docs cleanup commit unless explicitly requested.

For release commits:

- README media must point to the target version's evidence. The download link uses GitHub's latest release.
- RELEASE.md must describe the target release.
- docs/CHANGELOG.md must include the target release entry.
- GitHub Release notes must align with RELEASE.md / CHANGELOG.md.
- Package publish instructions must use exact target-version artifact filenames.
- Never document `twine upload dist/*`.
- Never document generic `ovsx publish ltcai-X.Y.Z.vsix` without the `dist/` path.
- Prefer `dist/ltcai-X.Y.Z.vsix` for VS Code Marketplace and Open VSX examples.

---

## Testing Requirements

In Windows CI, never chain native commands in one PowerShell step unless it uses PowerShell 7.4 or later and begins with both `$ErrorActionPreference = 'Stop'` and `$PSNativeCommandUseErrorActionPreference = $true`. Otherwise split the commands into separate named steps so a later success cannot mask an earlier native failure.

Before completion:

- Run affected tests
- Run unit tests
- Run validation checks
- Run build verification
- Fix failures before completion
- Add tests for important new behavior

---

## Build Requirements

When applicable:

- Run Python validation/build checks
- Run npm validation/build checks
- Run package builds
- Verify artifacts are generated successfully
- Fix build failures before reporting completion

---

## Release Requirements

For release work:

- Bump all required version files consistently
- Generate exact-version artifacts only
- Validate release artifacts before reporting completion
- Use exact artifact paths
- Do not use `dist/*` for upload or release commands
- Require PRs, every core CI check, and an up-to-date branch on `main`. Run the full matrix on PRs targeting `main` or by manual dispatch. A `main` push triggers `release.yml` directly; it verifies the full green PR run and that the tested tree matches the merged release commit, runs `cargo xtask bump-version --check` + `docs:check-current` + `docs:check-languages`, tags and attaches exact-version assets, then chains `publish.yml` (CD), which independently verifies the tagged tree. Use `[skip release]` in the squash commit message for maintenance or pre-release changes. CI and Release retain manual dispatch. Consider GitHub Merge Queue for multiple contributors; add the `merge_group` CI trigger and queue evidence verification before enabling it.
- Keep GitHub Markdown documentation strictly separated by language (`npm run docs:check-languages`): canonical root and `docs/*.md` files must be pure English (zero Hangul outside the Korean language-switcher badge), and Korean mirrors live in `README.ko.md` and `docs/ko/*.md`.

Expected artifact naming:

- `dist/ltcai-X.Y.Z-py3-none-any.whl`
- `dist/ltcai-X.Y.Z.tar.gz`
- `dist/ltcai-X.Y.Z.vsix`
- `ltcai-X.Y.Z.tgz`
- `src-tauri/target/release/bundle/dmg/Lattice AI_X.Y.Z_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_X.Y.Z_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_X.Y.Z_x64_en-US.msi`

Manual package publish commands must use exact target-version filenames.

---

## Git Requirements

When work is complete:

- `git add`
- `git commit`
- `git push`

Use meaningful commit messages.

Do not leave completed work uncommitted.

Do not leave committed work unpushed.

---

## Forbidden

Do not:

- Deploy live production server infrastructure unless explicitly requested
- Force push
- Remove rollback paths without justification
- Skip tests after major refactors
- Skip builds after major refactors
- Leave stale current-release documentation after release/version work
- Document unsafe `dist/*` publish commands

---

## Final Report

Provide only the final report.

Include:

1. Summary of work completed
2. Architecture changes
3. Files changed
4. Tests executed
5. Build results
6. Documentation sync result
7. Markdown files checked
8. Markdown files updated
9. Stale current-version references fixed
10. Historical version references intentionally preserved
11. Commit hash
12. Push result
13. Remaining technical debt
14. Risks or follow-up items
15. Recommended next refactor

## Changes in 15.8.0

Run `npm ci` in the checkout to generate the OpenAPI schema and types from the Rust contract fragments. Run `npm run frontend:openapi` after editing a contract. Build the Studio assets with `npm run build:assets` before packaging or visual tests. Generated files stay outside Git.

Supply a reference passage with the multi-agent goal. The run model receives that passage. The source badge requires the verifier to cite the builder and the local grounding engine to support every detected claim in the builder answer. Check the authenticity of the reference yourself. Missing evidence or conflicting numbers require review.
