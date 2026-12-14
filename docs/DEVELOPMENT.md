[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./DEVELOPMENT.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/DEVELOPMENT.md)

# Develop Lattice AI

[First 30 minutes for developers](MINIMAL_MENTAL_MODEL.md)

Start with the [Developer Quick Start](../README.md#developer-quick-start) to verify file import and search. If you already have the app running, use the [architecture map](../ARCHITECTURE.md#where-to-change-code) to find the code for the feature you want to change.

## Run Web Studio from source

From the checkout root on macOS or Linux, use Python 3.11+, Node.js 22.12+ (or a supported newer Node version), Rust 1.100.0 to match CI, and the native build tools from the Developer Quick Start. Run each line in order.

```bash
python3 -m venv .venv
.venv/bin/python -m pip install -e ".[dev]"
npm ci
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host
LATTICEAI_HOST_BIN="$PWD/rust/target/debug/lattice-host" \
  LATTICEAI_WORKER_PYTHON="$PWD/.venv/bin/python" node bin/ltcai.js
```

Open [Web Studio](http://127.0.0.1:4825/app), or use the port printed by the host if `4825` was busy. To test chat with MLX on Apple Silicon, add the local model dependencies with `.venv/bin/python -m pip install -e ".[local]"`.

Run `npm run frontend:dev` in another terminal when editing UI code. For worker-only iteration, use `LATTICEAI_PORT=4835 npm run dev`. That command reloads the Python compute worker on changes.

## Pick the checks for your change

Run the smallest affected gate while iterating. Before committing broad
runtime, API, UI, or release work:

```bash
npm run lint
npm run typecheck
npm run test:frontend
npm run test:unit
npm run docs:check-links
npm run rust:lint          # fmt --check + clippy -D warnings
npm run rust:test
```

Use these when the change touches the relevant surface:

```bash
npm run test:integration
npm run test:visual
npm run test:coverage
npm run test:frontend:coverage
npm run desktop:tauri:check
npm run release:evidence
npm run release:artifacts
npm run release:validate
```

### `npm run lint` — ten members, in this order

1. `lint:python` — `ruff format --check .` and `ruff check .` (with `"BLE"` blind-except detection, global McCabe `max-complexity <= 20` with zero `C901` exemptions, production `S608`, and minimal Bandit per-file ignores) then `mypy`. Fix formatting with `ruff format .` and lint locally (`ruff check --fix`) before arguing with the rule; mypy errors name the module under `latticeai/`.
2. `lint:visual` — `node --check` on every `tests/visual/*.js`, `*.cjs`, and `tests/visual/mock_server/*.cjs`. A syntax error in a screenshot spec fails here, not in Playwright.
3. `lint:frontend` — `scripts/lint_frontend.mjs`: `tsc --noEmit` (TypeScript 7.0.2 with `"noUncheckedIndexedAccess": true`) plus static checks over `frontend/` and `static/app`.
4. `frontend:openapi:check` — Run `npm ci` in the checkout to generate the OpenAPI schema and types from the Rust contract fragments. Run `npm run frontend:openapi` after editing a contract. Build the Studio assets with `npm run build:assets` before packaging or visual tests. Generated files stay outside Git.
5. `scripts/check_i18n_literals.mjs` — no user-facing string literals in `frontend/src` TS/TSX. Move the words into the matching `frontend/src/i18n/` namespace (both `ko` and `en`).
6. `check:i18n-namespaces` — a lazy chunk may only read keys whose namespace it imports. Import the namespace module from the route, do not reach into a sibling dictionary.
7. `check:bundle` — initial JS gzip closure stays under 150 KiB. Heavy UI belongs behind `React.lazy`. Do not raise the budget to hide a sync import.
8. `check:server-i18n` — routers listed in `scripts/check_server_i18n.mjs` (`LOCALIZED`) must raise through `http_error` / `translate`, never a quoted `detail=`, and non-router helpers (`worker_resilience.py`) are explicitly registered in `NON_ROUTER_HELPERS`. The gate fails closed (`exit 1`) on any unclassified `latticeai/api/*.py` module (`0 unclaimed`).
9. `scripts/check_release_evidence_bound.mjs` — see the binding paragraph below.
10. `check:max-file-lines` — see the line-limit paragraph below.

Three things left the local chain in 11.8.0 and must not be "restored" as
habits: `check:python` (ruff already parses every file on every CI test leg),
`check:legacy-debt` (the Python test is authoritative), and the extension
tests (CI invokes them directly on the 3.11 + ubuntu leg). See
[CI_AND_RELEASE_GATES.md](CI_AND_RELEASE_GATES.md).

### Coverage floors

The floors are not symmetrical, and that is deliberate. Python
(`[tool.coverage.report] fail_under = 90` in `pyproject.toml`) is a
**line-coverage** floor; branch measurement is off. Run
`npm run test:coverage`. A red report is uncovered product lines in
`latticeai/` — add a unit test, do not lower the floor
and do not hide the line with `pragma: no cover` unless the exclusion is
reasoned. The frontend (`vitest.config.mts`) pins **100% on statements,
branches, functions, and lines** with `all: true`, so an untested new module
is in the denominator. Run `npm run test:frontend:coverage`. A file that
vanishes from the text reporter is fully covered; confirm with
`--coverage.reporter=json-summary`. `frontend/src/i18n/**`,
`frontend/src/api/openapi.ts`, and `frontend/src/main.tsx` are excluded on
purpose.

### Max-file-lines (1,000)

`scripts/check_max_file_lines.mjs` fails any git-tracked
`*.py *.ts *.tsx *.js *.mjs *.cjs *.css *.rs` over 1,000 lines, tests
included. It exists because a 10k-line CSS file and twenty-seven other
oversize modules landed before anyone noticed — long files burn review and
conflict on every feature. Split by cohesion, not at line 1,000. Exempt only
generated paths (`frontend/src/api/openapi.ts`, `static/app/`,
`static/vendor/`, `src-tauri/gen/`). A new exemption for a hand-written file
is not a fix.

### Clippy `-D warnings` & parallel `cargo nextest`

`npm run rust:lint` is `cargo fmt --all -- --check` then
`cargo clippy --workspace --all-targets -- -D warnings` inside `rust/`. CI
runs the same. The workspace no longer carries blanket `#![allow]`. Fix the
diagnostic at the source; do not re-allow it. Format drift is `cargo fmt`
in `rust/`.

`npm run rust:test` (`scripts/run_rust_tests.mjs`) runs
`cargo nextest run --manifest-path rust/Cargo.toml --workspace` in parallel
(plus doctests) whenever `cargo-nextest` is installed, scrubbing ambient
connector env vars (`LATTICEAI_TELEGRAM_BOT_TOKEN`, `TELEGRAM_BOT_TOKEN`) so
fixture parity tests stay deterministic, and falls back to
`cargo test --workspace` when `cargo-nextest` is absent.

### Fuzzing model headers

The GGUF, safetensors and `config.json` parsers in `lattice-model-manifest` have
`cargo-fuzz` targets in `rust/fuzz`, a separate workspace that needs a nightly
toolchain. Export the seed corpus, then fuzz for as long as you like:

```sh
cd rust
cargo test -p lattice-model-manifest --test mutation export_fuzz_seed_corpus -- --ignored
cd fuzz
cargo +nightly fuzz run gguf_header -- -max_total_time=600
```

The other targets are `safetensors_header` and `model_config`. CI runs each for
60 seconds. Every pull request also runs the stable mutation test in
`rust/lattice-model-manifest/tests/mutation.rs`. A crash input lands in
`rust/fuzz/artifacts/<target>/`. Turn it into a case in that test before you
fix the parser.

### Docs checks

Run `npm run docs:check-links` and `npm run docs:check-languages` for both translations. Run `npm run docs:check-current` for release notes, artifact references, and README screenshots or GIFs.

### Release-evidence binding

`scripts/check_release_evidence_bound.mjs` (lint member 9) checks that
`output/release/vX.Y.Z/SCREENSHOT_INDEX.md` still names the live
`static/app/asset-manifest.json` digest and the visual mock-server
fingerprint. It exists so a later `npm run build:assets` cannot ship
screenshots of an older UI, and so a mock-server edit cannot leave the
evidence describing a panel the tree no longer produces. Fix: run
`npm run build:assets` then `npm run release:evidence` (needs Playwright
Chromium and `ffmpeg`); the capture writes only to
`output/release/vX.Y.Z/`. `LTCAI_SKIP_RELEASE_EVIDENCE_BOUND=1` is the
capture script's own hatch, not a commit-time escape.

## Verifying a crate move

For ingestion changes, run `cargo nextest run -p lattice-ingest-core -p lattice-ingest -p lattice-code-grammar -p lattice-rag` from `rust/`. The core tests cover parsing and reconciliation. The route tests exercise compatibility imports, authorization, and the graph writer. Ingestion and RAG share code segmentation through `lattice_code_grammar::ast`. CI checks ingestion dependencies with `cargo xtask layers`. A new dependency on either ingestion crate fails the check.

For retrieval changes, run `cargo nextest run -p lattice-search -p lattice-retrieval -p lattice-rag -p lattice-chat` from `rust/`. `lattice-search` (L2) owns the search engines: BM25F, native HNSW, vector, hybrid, temporal ranking, reranking, grounding, and context assembly. It also holds the retrieval state (`lattice_search::state`), the native HNSW index (`lattice_search::hnsw`) and, behind the `eval` Cargo feature, the RAG evaluation harness (`lattice_search::eval`). It has no HTTP dependency. `lattice-retrieval` (L3) keeps the memory, brain, chronicle, command-center, collections, evidence, garden, knowledge-graph, and search routes and callers import engine modules from `lattice_search::` directly. `lattice-platform-agent`, `lattice-chat`, `lattice-rag`, and `lattice-bench` depend on the engine directly, so a route change no longer recompiles them. `lattice-rag` is an L3 feature crate because it composes the engine and only the host uses it; its recall tests reach `lattice_search::eval::rag_eval` through a development dependency that enables `eval`. `cargo xtask layers` also rejects any new cross-crate `pub use lattice_*` re-export, so a moved module is imported from its owning crate rather than kept at its old path.

The engine owns llama.cpp bindings in `lattice_engine::sys`. Run `cargo check -p lattice-engine --features native-llama` from `rust/` with `LATTICEAI_LLAMA_CPP_DIR` pointing to a prefix containing `include/llama.h` and `lib/`. Default builds use the stub. Run both `perf_bench` and `harness_bench` with `cargo run -p lattice-bench --example <name> -- <args>`. Import scheduling and index routes from `lattice_ingest::jobs`. No queue migration is needed.

For platform changes, run `cargo nextest run -p lattice-platform-state -p lattice-platform-knowledge -p lattice-platform-core -p lattice-platform-agent -p lattice-host` from `rust/`. `lattice-platform-state` tests the workspace writer and review ledger. The host mounts knowledge routes directly, and the parity tests exercise their compatibility exports. `lattice-platform-core` owns the other agent-free routes and `lattice-platform-agent` keeps the tool surface and the governance handlers that call the agent kernel; the [`lattice-platform-agent` map](../rust/lattice-platform-agent/ARCHITECTURE.md) lists which domain lives where.

Verify the knowledge and state extraction at its commit with `cargo xtask move-proof 25d3fa9b --map crate::knowledge=crate --map crate::http_reply=lattice_auth::http_reply --map crate::adminops::admin=crate::org_policy --map crate::workspaceos::workspace=lattice_platform_state::workspace --map crate::governance::review_queue=lattice_platform_state::review_queue --map super::audit=lattice_audit::audit --map lattice_auth::workspace_scope_from_request=crate::workspace_scope_from_request --allow rust/lattice-xtask/move_proofs/platform_knowledge.json -- rust/lattice-platform-core/src rust/lattice-platform-knowledge/src rust/lattice-platform-state/src rust/lattice-auth/src rust/lattice-host/src/gateway/product.rs`.

The ingestion and retrieval moves have recorded proofs: `cargo xtask move-proof 680dfe59 --map lattice_ingest=lattice_ingest_core --map lattice_core::tokens=lattice_base::tokens --allow rust/lattice-xtask/move_proofs/ingest_core.json -- …` and `cargo xtask move-proof 369859c3 --map lattice_retrieval=lattice_retrieval_engine -- rust/lattice-retrieval/src rust/lattice-retrieval-engine/src`. The platform move is `cargo xtask move-proof 24679d5c --map lattice_platform=lattice_platform_core -- rust/lattice-platform/src rust/lattice-platform-core/src rust/lattice-agent/src/kernel/workflow`. The worker seam move is `cargo xtask move-proof cd6889d2 --map lattice_core::worker=lattice_inference::worker --map lattice_core::llm_http=lattice_inference::llm_http --map lattice_core::embedding_contract=lattice_inference::embedding_contract --map lattice_core::sha256_bytes=lattice_base::runtime::sha256_bytes --map lattice_core::graph_write::pyaux::hex_lower=lattice_base::runtime::hex_lower --map crate::embeddings::EmbeddingIndexContract=crate::embedding_contract::EmbeddingIndexContract --map crate::chat_layout=lattice_base::chat_layout --map crate::db=lattice_store --map crate::sha256_bytes=lattice_base::runtime::sha256_bytes -- rust/lattice-core/src rust/lattice-base/src rust/lattice-inference/src rust/lattice-agent/src`. The connection and redaction move is `cargo xtask move-proof 2ee122e6 --map lattice_core::redact_pii_and_secrets_value=lattice_base::redact::redact_pii_and_secrets_value --map lattice_core::redact_pii_and_secrets=lattice_base::redact::redact_pii_and_secrets --map lattice_core::messages=lattice_base::messages --map lattice_core::db::open_read_write=lattice_store::open_read_write --map lattice_core::redact=lattice_base::redact --map lattice_core::chat_layout=lattice_base::chat_layout --map lattice_core::db=lattice_store --allow rust/lattice-xtask/move_proofs/store_base.json -- rust/lattice-core/src rust/lattice-base/src rust/lattice-store/src rust/lattice-agent/src`.

Run `cargo xtask move-proof BASE -- OLD_PATH NEW_PATH` from the repository root. Include the source files donating methods and the destination crate. The command compares the number of occurrences of each function name and SHA-256 of its tokenized body, including methods and default trait implementations. It reads the base commit and the working tree, including untracked Rust sources. An explicit `--map old::module=new::module` recognizes a moved module prefix in a Rust path, and `--map old::item=new::module::item` matches a re-exported item named in full. Paths inside macro bodies such as `json!` are not normalized, so a renamed call there appears as a difference to record with `--allow`. For deliberate edits, `--allow FILE` reads a JSON object mapping each exact reported difference to a reason. Unused exceptions fail verification.

## House rules

**Honesty.** A stub is a stub. A capability that cannot complete surfaces
`unavailable` / `skipped` / `simulation` / `awaiting_approval` with a reason
— never a fabricated success, score, or record. A remaining `—` in
[FEATURE_STATUS.md](../FEATURE_STATUS.md) or
[SURFACE_PARITY.md](SURFACE_PARITY.md) states why it is a design boundary.
Do not write "Current" over a surface that 404s. See
[PROJECT_PRINCIPLES.md](./PROJECT_PRINCIPLES.md).

**Fail-closed verification is law.** An unverifiable agent outcome is
`NEEDS_REVIEW`, not success. An unknown permission case is a refusal. A
policy-less tool takes its most dangerous plausible class. The worker
allowlist answers `404` for everything it does not name. Graph scope errors
do not silently widen. Change-proposal approval whose base SHA no longer
matches is a **409**, never a merge and never a silent overwrite. Additive
creates may run with minimal friction; mutations and deletions of existing
user files are staged as review proposals (`change_proposal`) and applied
exactly as reviewed.

**Korean UX is the default.** Author product copy in Korean first; ship the
English pair in the same `registerCopy` table. `t()` falls back to
`COPY.ko`. The first-run `LanguageChooser` is on every onboarding step.
Do not leave an English literal on a path a Korean reader will see — the
i18n gates exist to catch that, and the remaining English API `detail`
strings are a named gap in [ROADMAP.md](ROADMAP.md), not a style.

**Tokens-only CSS.** React color lives in `frontend/src/styles/tokens.css`
and is consumed as `hsl(var(--token))`. No hex on a themed surface. Put a
new rule in the narrowest `frontend/src/styles/experience/` file. Do not
add another competing shell or composer rule to `styles.css`. No glass —
the 11.7.0 elevation ladder is the vocabulary.

**Workspace `null` = personal.** `DEFAULT_WORKSPACE_ID` is `"personal"`.
Reads treat a NULL or blank `workspace_id` as personal visibility.
Production `GraphWriter::open` stamps `"personal"` when a write omits a
workspace. A request that names two different workspaces (header vs.
query/body) is 403. Do not invent a second default string, and do not
treat NULL as "visible to every tenant".

## Documentation sync

Update the English and Korean guides affected by your change. Keep the [README](../README.md) focused on the first run and the [architecture map](../ARCHITECTURE.md) focused on code ownership. See the [release guide](../RELEASE.md) for package names and the [changelog](CHANGELOG.md) for version history.

### Release CI and npm host installation

CI records the tree from the checked-out PR merge commit after checking its second parent against the PR head. Release and CD compare that tree with the target commit and require the full job set in the latest CI attempt. When changing job names or the Python matrix, update `requiredJobs` in `scripts/verify_release_ci.mjs`. If evidence is missing, dispatch full CI on the exact main commit, then dispatch Release. Only the explicit manual path accepts that evidence.

Run `node scripts/check_rust_ci.mjs` after changing workspace membership. Each package belongs to one Linux nextest job and each doctestable package to one doctest job. The Windows workspace job remains independent. Only the Dependabot workflow can queue eligible minor or patch updates. It checks the live head and bot identity without checking out PR code.

Before releasing, configure the repository variable `HOST_PUBLIC_KEY` with a PEM Ed25519 SPKI public key and the secret `HOST_PRIVATE_KEY` with its PKCS#8 private key. Generate the pair offline. To rotate, replace both settings together before packing a new version and retain the old public key for verifying earlier versions. Never replace an existing version's manifest with one signed by another key. The npm tarball pins the public key in `scripts/host-public.pem`. The release job signs the version, target names, byte sizes and SHA-256 digests of the hosts and core packages. CD refuses incomplete or modified bundles.

`scripts/host_assets.cjs` drives both runner matrices and the installer. Every listed runner must build the host, install the packed CLI from a temporary home, report the expected version and pass a local health and shutdown check before publication. A failed target blocks release. To withdraw support, remove its entry before rebuilding the release. An offline install can reuse a verified cache under `bin/native/<target>/<version>`. Move an invalid cache aside before running `npm rebuild ltcai`. Explicit `LATTICEAI_HOST_BIN` or `LTCAI_HOST` paths and custom hosts in `~/.ltcai/bin` remain user-managed.
