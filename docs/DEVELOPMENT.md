[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./DEVELOPMENT.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/DEVELOPMENT.md)

# Develop Lattice AI

[First 30 minutes for developers](MINIMAL_MENTAL_MODEL.md)

Start with the [Developer Quick Start](../README.md#developer-quick-start) to verify file import and search. If you already have the app running, use the [architecture map](../ARCHITECTURE.md#where-to-change-code) to find the code for the feature you want to change.

## Isolated verification

Use a fresh data folder, a separate home and a free loopback port for each test host. Run `serve --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs` with the chosen port. Import only synthetic files. Check `/health`, run keyword search, then stop the process you started. To compare allocators, run `cargo run -p lattice-bench --example allocator_system -- --documents 500 --settle-seconds 2` from `rust` in both builds. Compare live and settled footprint separately. Measure page, shell and host processes separately.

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
8. `check:server-i18n` — server messages come from `lattice_base::messages`. The script checks routers of a Python product API and passes when, as now, there is none.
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

### Proofs and models

Four checks cover the code that decides whether the assistant may act and whether an answer
may still be shown:

- **Models:** Loom runs two or three threads in every order on the real lease, ledger and
  publication gate. They are part of `cargo test`.
- **Orders of the workflow store:** a test of our own runs its writers in every order on a
  real database. It is part of `cargo test` too.
- **Proofs:** [Kani](https://model-checking.github.io/kani/) checks every value instead of
  examples. The proofs are in the `proofs.rs` files and are only compiled by Kani.
- **State machines:** `rust/formal/` describes the lease, the publication gate, held inputs and
  a durable workflow run in TLA+. TLC visits every state of small versions of them. Each model
  is also run without the rule that it depends on, and that run has to fail.

Run the proofs after a change to one of those files. It takes a few minutes and a few GB of memory:

```bash
cargo install --locked kani-verifier --version 0.69.0
cargo kani setup
cd rust
(cd lattice-control-core && cargo kani -Z stubbing)
(cd lattice-chat && cargo kani -Z stubbing)
(cd lattice-agent && cargo kani -Z stubbing)
```

| Part | Proved | Limits of the proof |
| --- | --- | --- |
| Lease word | No action is spent twice and nothing comes back after a revocation, from any of its 2^64 values and after any number of steps | The generation starts again after 16,777,216 revocations of one lease |
| Permit | It acts at most once, and only on the state it was given for | The hash of the action is assumed to be right |
| Lease and deadline | No lease above the ceiling is valid, and a deadline ends with its boot | Up to six targets, names of one character |
| Held inputs | Worker and guard never both let go, and the guard leaves alone what a person holds | All eight slots. The guard's whole run is proved for one fixed mix of slot states |
| Publication gate | No permit survives a revocation, a closure or a reopening | Three scopes, the most one answer uses |
| Workflow approval | It is used up once, in time, and never reaches a cancelled run | One step. The token comparison may answer anything |

The state machines need Java and the
[TLA+ tools](https://github.com/tlaplus/tlaplus/releases/tag/v1.7.4). They are written by hand, so
they show that the design is right and not that the code follows it. The workflow model assumes one
runner for each run at a time. With two, a step can run twice. CI checks the state machines on every
pull request, and each proof when its crate changes and before a release. To check the state machines:

```bash
node scripts/check_formal_models.mjs path/to/tla2tools.jar
```

Kani looks at one thread at a time. That threads see each other in time is checked by the
models only, and the database statement that keeps two writers apart by the tests only.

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

For ingestion changes, run `cargo nextest run -p lattice-ingest-pipeline -p lattice-ingest -p lattice-code-grammar -p lattice-rag` from `rust/`. The pipeline tests cover parsing and reconciliation. The route tests exercise compatibility imports, authorization, and the graph writer. Ingestion and RAG share code segmentation through `lattice_code_grammar::ast`. CI checks ingestion dependencies with `cargo xtask layers`. A new dependency on either ingestion crate fails the check.

For retrieval changes, run `cargo nextest run -p lattice-search -p lattice-retrieval -p lattice-rag -p lattice-chat` from `rust/`. `lattice-search` (L2) owns the search engines: BM25F, native HNSW, vector, hybrid, temporal ranking, reranking, grounding, and context assembly. It also holds the retrieval state (`lattice_search::state`), the native HNSW index (`lattice_search::hnsw`) and, behind the `eval` Cargo feature, the RAG evaluation harness (`lattice_search::eval`). It has no HTTP dependency. `lattice-retrieval` (L3) keeps the memory, brain, chronicle, command-center, collections, evidence, garden, knowledge-graph, and search routes and callers import engine modules from `lattice_search::` directly. `lattice-platform-agent`, `lattice-chat`, `lattice-rag`, and `lattice-bench` depend on the engine directly, so a route change no longer recompiles them. `lattice-rag` is an L3 feature crate because it composes the engine and only the host uses it; its recall tests reach `lattice_search::eval::rag_eval` through a development dependency that enables `eval`. `cargo xtask layers` also rejects any new cross-crate `pub use lattice_*` re-export, so a moved module is imported from its owning crate rather than kept at its old path.

The engine owns llama.cpp bindings in `lattice_engine::sys`. Run `cargo check -p lattice-engine --features native-llama` from `rust/` with `LATTICEAI_LLAMA_CPP_DIR` pointing to a prefix containing `include/llama.h` and `lib/`. Default builds use the stub. Run both `perf_bench` and `harness_bench` with `cargo run -p lattice-bench --example <name> -- <args>`. Import scheduling and index routes from `lattice_ingest::jobs`. No queue migration is needed.

For platform changes, run `cargo nextest run -p lattice-platform -p lattice-platform-agent -p lattice-host` from `rust/`. The host mounts agent-free routes from `lattice-platform`, which also owns the workspace writer and review ledger. Import those modules through `lattice_platform::`. The [agent platform map](../rust/lattice-platform-agent/ARCHITECTURE.md) covers tools and governance handlers that call the agent kernel. Existing data and HTTP paths need no migration.

Use the original source trees for historical move proofs. The baselines were `25d3fa9b` for platform knowledge and state, `680dfe59` for ingestion, `369859c3` for retrieval, `24679d5c` for platform routes, `cd6889d2` for worker calls and `2ee122e6` for connections and redaction. See the [platform map](../rust/lattice-platform/ARCHITECTURE.md) and crate roots for current module paths.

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

CI records the tree from the checked-out PR merge commit after checking its second parent against the PR head. Release and CD compare that tree with the target commit and require the full job set in the latest CI attempt. When changing job names or the Python matrix, update `requiredJobs` in `scripts/verify_release_ci.mjs`. The TLA+ models, the Kani proofs, the cases of the plugin packs and the live Windows desktop tests run on every PR too, and a release requires them. If evidence is missing, dispatch full CI on the exact main commit, then dispatch Release. Only the explicit manual path accepts that evidence.

Run `node scripts/check_rust_ci.mjs` after changing workspace membership. Each package belongs to one Linux nextest job and each doctestable package to one doctest job. The Windows workspace job remains independent. Only the Dependabot workflow can queue eligible minor or patch updates. It checks the live head and bot identity without checking out PR code. It runs on `pull_request`, because GitHub refuses to start `pull_request_target` workflows in public repositories by default.

Before releasing, configure the repository variable `HOST_PUBLIC_KEY` with a PEM Ed25519 SPKI public key and the secret `HOST_PRIVATE_KEY` with its PKCS#8 private key. Generate the pair offline. To rotate, replace both settings together before packing a new version and retain the old public key for verifying earlier versions. Never replace an existing version's manifest with one signed by another key. The npm tarball pins the public key in `scripts/host-public.pem`. The release job signs the version, target names, byte sizes and SHA-256 digests of the hosts and core packages. CD refuses incomplete or modified bundles.

`scripts/host_assets.cjs` drives both runner matrices and the installer. Every listed runner must build the host, install the packed CLI from a temporary home, report the expected version and pass a local health and shutdown check before publication. A failed target blocks release. Every target also ships `lattice-egressd`, and macOS ships `lattice-control` and `lattice-inputguard`. They are listed under `helpers` in the signed manifest and installed beside the host with the same size and SHA-256 checks. `scripts/build_native.mjs host` and `npm run desktop:tauri:build` build the helpers first, sign them on macOS, and compile the SHA-256 of `lattice-egressd` into the host, so never sign that helper again afterwards. The desktop app keeps its helpers in `Resources/helpers`. To withdraw support, remove its entry before rebuilding the release. An offline install can reuse a verified cache under `bin/native/<target>/<version>`. Move an invalid cache aside before running `npm rebuild ltcai`. Explicit `LATTICEAI_HOST_BIN` or `LTCAI_HOST` paths and custom hosts in `~/.ltcai/bin` remain user-managed.

### Packs in a build

macOS and Linux targets also ship `lattice-inferd` for speech, `lattice-pluginhostd` and one file with every signed pack, `lattice-packs-<target>.shelf`. `scripts/build_native.mjs` builds the packs of `plugins/`, signs them and compiles the public key into the host, so it needs the `wasm32-unknown-unknown` target. Set `LATTICE_PACKS_SIGNING_KEY` to a base64 Ed25519 seed of 32 bytes to use one key for all builds. Without it every build makes its own key and trusts only its own packs. `LATTICE_PACKS` limits the build to a comma-separated list of pack ids. The installer unpacks the file into `packs/` beside the host, and the desktop app keeps the packs in `Resources/packs`.

After a build run `node scripts/smoke_packs.mjs` to start that host in an empty home and run the recorded cases of every pack through `/api/packs`. Name packs as arguments to run only those. With experimental packs in the build (`LATTICE_PACKS_LABS=1`), `node scripts/smoke_labs.mjs` takes each of them through its whole job in two hosts, and `node scripts/smoke_nearby.mjs` opens the pages for phones and headsets in Chromium. `LATTICE_MODELS` names a folder with small models for the packs that need one.

On Linux, the mail and MQTT packs have a test against real servers. Install Dovecot with LMTP, Postfix, Mosquitto with its clients, and Bubblewrap, build the packs with `cargo pack build local-mail` and `cargo pack build hw-mqtt` in `plugins`, and the network helper with `cargo build -p lattice-egress` in `rust`. Then run this from `rust` as root:

```bash
../scripts/with_mail_and_mqtt.sh cargo test -p lattice-host --test mail_and_mqtt -- --ignored
```

The script starts the servers on this computer only, with made-up accounts and a certificate of its own, and removes them afterwards. The mail server refuses every address outside `mail.test`.

## Paired devices and offline pack checks

Run `cargo test -p lattice-sync` from `rust` with UDP and TCP loopback available. `cargo test -p lattice-host --test paired_devices --test paired_binaries` starts two whole hosts with their own folders and ports, the second file as two real programs. They pair over HTTP and check sync, conflicts, a killed host, a revoked device, chosen collections, a moved workflow, a relay and delegated indexing.

`lattice-sync` keeps keys, edits and trust and never touches the graph. `rust/lattice-host/src/gateway/devices` connects it to the graph, the review queue, workflows and the text models. Indexing goes to another device only after both were measured with meaningless text, and only when the remote p95 plus a margin beats the local one. An empty window denies it. The answer carries a signed receipt that is checked and stored in the audit chain.

Use `rustup target add wasm32-wasip2` and run `cargo build --target wasm32-wasip2` in each changed pack. These libraries operate on caller-provided data. Building them does not install a plugin or migrate a workspace. Run the native relay tests with TCP loopback enabled. Provision fresh session IDs and one-time tokens over a private channel and encrypt content before framing.
