[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./CI_AND_RELEASE_GATES.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/CI_AND_RELEASE_GATES.md)

# CI & Release Gates

> **Status: canonical** — updated 2026-12-31. Current release: **16.2.0 — Trusted Local Workspace**.

Reference for the GitHub Actions workflows that guard `main` and releases, the
supply-chain hardening applied to them, and the recommended branch-protection
configuration. Companion to [`SECURITY_AUDIT.md`](SECURITY_AUDIT.md) and
[`BENCHMARKS.md`](BENCHMARKS.md).

## Workflows

| Workflow | File | Triggers | Purpose |
| --- | --- | --- | --- |
| CI | `.github/workflows/ci.yml` | PRs to `main`, manual dispatch, daily (visual only) | 20 checks plus checkout evidence: Frontend/i18n/docs/language-purity/extensions/100% Vitest, Python 3.11/3.14 Ubuntu matrix, Build/wheel smoke, split Ubuntu Rust `nextest` (`rust-core` + `rust-runtime`), Windows Rust `nextest` (`rust-windows`), macOS Tauri tests (`rust-macos`), digest-pinned Docker smoke (`docker-smoke`), and Playwright Visual Smoke (`visual`). `rust-windows` and `linux-desktop` capture real screens and drive windows on them, and `editor-and-browser` runs the JetBrains plugin and the Firefox extension |
| Release | `.github/workflows/release.yml` | `main` push, version tags, manual dispatch | Verifies the full green merged PR and an identical tested tree, skips `[skip release]`, checks version and docs, builds the artifacts, then tags, publishes the GitHub Release and chains CD |
| CD | `.github/workflows/publish.yml` | `workflow_call`, GitHub Release `published`, dispatch | Independently verifies CI for the exact tagged tree, reuses checksum-verified release artifacts, and publishes idempotently |
| Sidecar E2E | `.github/workflows/e2e-sidecar.yml` | tags, relevant PR paths, nightly cron, dispatch | Live sidecar Playwright first-value loop with 15s APT mirror failover |
| Retry jobs without a runner | `.github/workflows/retry-lost-jobs.yml` | After CI, Sidecar E2E, Release or CD ends without success | Runs only the jobs that no runner took again in the same run, with growing waits and at most five times |
| Keep the C++ libraries of the packs ready | `.github/workflows/warm-pack-libraries.yml` | Pushes to `main` that change their sources, every third day, manual dispatch | Builds or reads the cached Z3 and OpenCASCADE |
| Nightly RAG Eval | `.github/workflows/nightly-rag-eval.yml` | nightly cron, dispatch | Requires the deterministic retrieval report and fails on workspace leaks, fabricated citations, bad metrics, or failures from configured targets. Warns when both endpoints are unset. |
| Dependency Audit | `.github/workflows/dependency-audit.yml` | Release and CD calls, tags, weekly cron, dispatch | `pip-audit` + `npm audit` + `cargo-audit` for `rust`, `rust/fuzz`, `src-tauri` and `plugins` + CycloneDX SBOMs. Unmaintained or unsound crates are listed and do not fail the job |
| PostgreSQL planning contract | `.github/workflows/postgres-integration.yml` | Manual dispatch | Rust checks consent, dry runs and overwrite protection. SQLite remains the sole writer. No container starts. |

Release and CD serialize their runs. The reusable dependency audit separates concurrency groups and artifact names for Release, CD and standalone runs. Both callers pass the verified commit to all four checkout steps. A failed or skipped audit blocks tagging and publication, including paths using `always()`. The Release gate runs `cargo xtask bump-version --check` before the builds. `ci.yml` sets top-level `permissions: contents: read` by default.

## CI Job Architecture (`ci.yml`)

### 0. Scope (`scope`)
Records the tested tree and runs `scripts/ci_scope.mjs`, which decides whether this change needs the jobs `rust-windows`, `rust-macos` and `formal-proofs`:
- Everything runs when the version changes, when the current version has no tag yet, for a manual dispatch, when `ci.yml`, `.github/actions/` or the scripts behind the scope change, and whenever the changed files are unknown.
- Otherwise the Windows and macOS jobs run when a file that their build or tests read changes. Each Kani proof runs when its crate or a workspace crate that it depends on changes. A test compares these lists with the files that the Rust sources include.
- All other jobs always run.

### 1. Single-Run Frontend, Extensions & Docs (`frontend`)
Runs once on `ubuntu-latest` (instead of duplicating across every Python matrix leg):
- `npm run lint:visual`, `npm run lint:frontend`, `npm run typecheck` (TypeScript 7.0.2 with `"noUncheckedIndexedAccess": true`)
- `node scripts/check_i18n_literals.mjs`, `npm run check:i18n-namespaces`, `npm run check:bundle`, `npm run check:server-i18n`
- `node scripts/check_release_evidence_bound.mjs`, `npm run check:max-file-lines`
- `npm run docs:check-current`, `npm run docs:check-links`, `npm run docs:check-languages`
- `node scripts/check_ubuntu_runner_compat.mjs --diagnostic`
- `node --test …` for the release tools, including `tests/pypi-release.test.mjs`, which checks that a PyPI upload is skipped only when both the wheel and the tar.gz exist
- `node --test tests/ltcai-launcher.test.cjs && npm run test:browser-extension && npm run test:vscode-extension`
- `npm run test:frontend:coverage` (`vitest.config.mts` pins 100% coverage on statements, branches, functions, and lines across the frontend test suite)

### 2. Python Matrix (`test`)
Two Ubuntu legs (`Test (Python <ver> on ubuntu-latest)`), while macOS Python 3.11 runs inside the unified `rust-macos` job to avoid duplicate macOS runner queues:

| Leg | OpenAPI sync | Python lint (`ruff` + `mypy`) | Unit tests | Coverage floor (>=90%) | Product readiness |
| --- | --- | --- | --- | --- | --- |
| 3.11 + ubuntu-latest | yes | yes (`ruff format --check .`, `BLE`, global McCabe <= 20 with zero `C901` ignores, Bandit `S608` + minimal ignores) | `pytest tests/unit/` | no | yes |
| 3.14 + ubuntu-latest | no | no | via `--cov` invocation | yes (`fail_under = 90`) | no |

### 3. Host tests and package build
After `frontend` and `test` pass, both run in parallel:
- **`rust-runtime`**: runs the native `lattice-host` integration suites (`binary_frontdoor`, `gateway_onedoor`, `harness_gateway`, `roadmap_section16_suite`) with `cargo nextest`. Locally, `npm run test:integration` boots the real host and Python worker, waits for a healthy front door, and then runs the same suites.
- **`Build package` (`build`)**: builds wheel + sdist (`python -m build`), checks metadata with `twine check`, and imports the installed wheel from a fresh venv outside the repository to confirm `latticeai.__version__`.

### 4. Split Parallel Ubuntu Rust Workspace (`rust-core` & `rust-runtime`)
Both jobs use `Swatinem/rust-cache` and pinned `taiki-e/install-action` for **`cargo-nextest`**:
`rust-core` runs formatting, Clippy, layer checks and `node scripts/check_rust_ci.mjs`. It also fetches the PDF engine that the app uses, checks its SHA-256, and compares the text and tables of the sample PDF files with their references. The script compares the actual commands in both jobs against Cargo metadata. Across `rust-core` and `rust-runtime`, all 39 packages run once under nextest and the 38 with doctest targets run once under `cargo test --doc`. Only `lattice-xtask` lacks a doctest target. The same script requires a `rust-macos` job on `macos-latest` that runs nextest for `lattice-sandbox`, `lattice-computer`, `lattice-desktop-macos`, `lattice-sys`, and `lattice-ipc`, so the real Seatbelt, Accessibility, sysctl, and Unix-socket code paths run on macOS as well as Linux.

`rust-runtime` first runs the **red-team regression corpus** in a step of its own, and then every other test, so that no test runs twice. Both steps name the same packages, which saves a second build. The job ends with `tests/ltcai-search.test.cjs`, which uses the host that is already built. The versioned cases are in `rust/fixtures/redteam/corpus.json` and cover prompt injection, forged windows, clipboard leakage, permission escalation, SQL and path escape. `rust/lattice-host/tests/red_team.rs` runs them against the guards of the real product in every permission mode; only the model and the desktop follow a script. `check_rust_ci.mjs` fails when the step is missing, can be skipped or ignored, or a category has no case. If a case fails, fix the guard and never the case. Raise `version` when cases are added, and raise the smallest counts in the test with them. The corpus runs on Linux and macOS, not on Windows.

### 5. Cross-Platform Rust, Desktop & Container Jobs (`rust-macos`, `rust-windows`, `linux-desktop`, `editor-and-browser`, `pack-cpp`, `plugin-packs`, `formal-proofs`, `tauri-linux-gtk`, `docker-smoke`)
- **`Rust (macOS platform crates, Python & Tauri)` (`rust-macos`)**: runs Python 3.11 MLX worker contract tests, `cargo nextest` for the five macOS platform crates (`lattice-sandbox`, `lattice-computer`, `lattice-desktop-macos`, `lattice-sys`, `lattice-ipc`), and `cargo test --manifest-path src-tauri/Cargo.toml` in a single `macos-latest` runner sharing one Cargo cache.
- **`Rust (Windows workspace tests)` (`rust-windows`)**: runs `cargo nextest run --workspace --no-fail-fast` and `cargo test --doc --workspace` on `windows-latest` in separate `pwsh` steps with `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` to avoid PDB I/O overhead. Each starts with `$ErrorActionPreference = 'Stop'` and `$PSNativeCommandUseErrorActionPreference = $true`, and the tests exercise Windows handle-pinned `safe_io.rs` and path semantics.
  Later steps of the same job, which reuse its build, read the screen of the runner and drive a window on it with real mouse and key input. They check clicks at several display scales, the clipboard, Windows Graphics Capture, windows of an administrator, and the installer rule that keeps started programs on this machine. Each runs even when an earlier step failed.
- **`Linux desktop (x11, sway & gnome)` (`linux-desktop`)**: builds the tests once, starts a real X server with openbox, a headless sway and a headless GNOME in turn, and runs `scripts/linux_desktops.sh` against each in a step of its own. In GNOME the test answers the sharing dialog the way a person does. Another step keeps a key of the encrypted data folder in a real GNOME keyring, reads it back, and exchanges keys with `secret-tool`. The dialogs of KDE are not covered.
- **`JetBrains plugin & Firefox extension` (`editor-and-browser`)**: tests the plugin inside IntelliJ IDEA and builds it, and loads the browser extension into Firefox.
- **`C++ libraries for plugin packs` (`pack-cpp`)**: builds Z3 and OpenCASCADE once with `scripts/pack_cpp.mjs`. `plugin-packs` and `rust-pack-cases` link the stored build through `.github/actions/pack-cpp`. The cache key covers the locked sources, the build profile and the compilers. `warm-pack-libraries.yml` keeps the cache of `main` ready, which every pull request may read. Without a cache the jobs build the libraries themselves.
- **`Rust (plugin packs)` (`plugin-packs`)**: works in `plugins/`: runs formatting and Clippy and tests the whole pack workspace. It then reads and turns pages on a braille display that the Linux kernel shows through `uhid`. It also talks to a USB serial device that the kernel plugs in through `usbip`: a gadget plays the device, and the port is served by `cdc_acm`, the driver of real adapters. `rust-pack-cases` runs `cargo pack check`, which builds every pack for release and replays its deployment cases.
- **`Formal proofs (Kani)` (`formal-proofs`)**: installs Kani once and proves `lattice-control-core`, `lattice-chat` and `lattice-agent` in separate steps.
- **`Docker image build smoke` (`docker-smoke`)**: builds the SHA256 digest-pinned multi-stage `Dockerfile`, checks that `lattice-host` links and that the image carries no Python interpreter, then starts the default container with `-p 4825:4825`. `/health` must report `access.require_auth: true`, and an anonymous `GET /api/network-boundary` must answer `401`.

### 6. Playwright visual smoke (`visual`)
- Runs on `ubuntu-24.04` for PRs targeting `main`, manual dispatches and daily at 03:17 UTC. Scheduled runs execute only `visual`.
- Both workflows use `.github/actions/setup-chromium`. Only the sidecar requests AppIndicator and WebKitGTK.
- Probes `ldconfig -p` for all 8 Chromium shared libraries first; skips `apt-get` completely when pre-installed on `ubuntu-24.04` (avoiding unnecessary Tauri/WebKit packages).
- Caches `~/.cache/ms-playwright` keyed on `package-lock.json` via `actions/cache@v6.1.0` and builds the Studio bundle with `npm run build:assets`.

## Supply-Chain Hardening: Pinned Actions

Every third-party `uses:` across all workflows is pinned to an **immutable commit SHA**:

| Action | Tag / Ref | Pinned commit SHA |
| --- | --- | --- |
| `actions/checkout` | `v7.0.1` | `3d3c42e5aac5ba805825da76410c181273ba90b1` |
| `actions/setup-python` | `v7.1.0` | `6d4fd22b20465ccc0f7354476588e8df7c9ca0e0` |
| `actions/setup-node` | `v7.1.0` | `949feb2413d6458794dcd2491c4babbbce0c15c1` |
| `actions/cache` | `v6.1.0` | `55cc8345863c7cc4c66a329aec7e433d2d1c52a9` |
| `actions/upload-artifact` | `v7.0.2` | `cf430e030ddbb5b0abf93d22962f4752f3646cd9` |
| `actions/download-artifact` | `v7.0.0` | `37930b1c2abaa49bbe596cd826c3c89aef350131` |
| `Swatinem/rust-cache` | `v2.9.3` | `d1527c8f67ef9af357290475d4af4b0fab8f12e0` |
| `dtolnay/rust-toolchain` | `stable` | `b725eda525362e7cf34af9a7243cac1e3f01a7ec` |
| `taiki-e/install-action` | `v2.90.11` | `073e1fd0bc889c9aee68dbaaa927cde1b5653a83` |

## Hard CI-to-CD Enforcement & Release Safety (`release.yml` -> `publish.yml`)

1. **Strict fail-closed CI verification:**
   - Both `release.yml` and `publish.yml` use `scripts/verify_release_ci.mjs` to verify the 20 required jobs and checkout evidence from the latest attempt, the merged PR's head, and that its tested tree equals the release tree based on the previous `main` commit.
   - If any check is missing or non-success, the PR branch is behind, or the trees differ, Release and CD stop. Manual releases may use a successful full CI dispatch on the exact `main` SHA.
   - A pull request that skipped the Windows, macOS or proof jobs cannot release. The check names the skipped jobs.
   - `retry-lost-jobs.yml` follows CI, Sidecar E2E, Release and CD. It runs the jobs that no runner took again in the same run, after 5, 10, 20, 30 and 30 minutes, up to attempt 6. It does nothing when any job really failed or was cancelled for another reason, or when a newer run has started. Jobs that passed are not repeated. GitHub starts this workflow from `main` only. By hand, use `gh run rerun <run-id> --failed`.
   - GitHub lists the jobs that had passed under the new attempt too, so the check still sees one complete attempt.
2. **Automatic post-CI release & premature-bump protection:**
   - A push to `main` starts `release.yml` directly without a duplicate full CI run.
   - If the commit message contains `[skip release]` or `[no release]`, auto-release is cleanly skipped (`should_release=false`).
   - If `v<version>` already exists on `origin`, ordinary `main` commits are cleanly skipped.
   - `verify-ci` only reads. It checks an existing tag against the commit and never makes one. `github-release` makes and pushes tag `v<version>` after every build has passed, just before it publishes the GitHub Release. A release whose build fails leaves no tag behind.
   - Links in the release notes that are relative to the repository become full addresses of the tag, because the release page does not resolve them. A link to a missing file stops the release.
   - Before the builds start, `verify-ci` runs:
     - `cargo xtask bump-version --check` (every manifest across Python, npm, Cargo, Tauri, OpenAPI, and VS Code must match),
     - `node scripts/check_current_release_docs.mjs` (release docs, changelog, and release evidence must match), and
     - `node scripts/check_doc_languages.mjs` (bilingual language purity and 100% EN↔KO parity must pass).
3. **Zero-duplicate CD (`publish.yml`):**
   - `release.yml` chains `publish.yml` via `workflow_call` immediately after publishing the GitHub Release and attaching exact-version assets + `SHA256SUMS-<version>.txt`.
   - `publish.yml` downloads and SHA-256 verifies the core assets directly from GitHub Release, publishes to PyPI, npm, VS Code Marketplace, and Open VSX idempotently, and skips macOS runner allocation when `Lattice AI_<version>_aarch64.dmg` is already attached.

See [`../RELEASE.md`](../RELEASE.md) for the release checklist and manual fallback commands.

## Recommended Branch Protection for `main`

Require pull requests and up-to-date branches (`strict: true`). Keep all 20 checks below required, including for admins. GitHub counts a job that this change does not need, and that was skipped, as passed; the release check does not. Before enabling Merge Queue, add `merge_group` CI and corresponding release verification.

Required status checks (blocking):
- `Tested tree & scope`
- `Frontend, extensions & docs`
- `Test (Python 3.11 on ubuntu-latest)`
- `Test (Python 3.14 on ubuntu-latest)`
- `Build package`
- `Rust (lint & core crates)`
- `Rust (agent, platform, chat & host)`
- `Rust (macOS platform crates, Python & Tauri)`
- `C++ libraries for plugin packs`
- `Rust (plugin packs)`
- `Rust (plugin pack cases)`
- `Rust (model header fuzzing)`
- `Rust (Windows workspace tests)`
- `Linux desktop (x11, sway & gnome)`
- `JetBrains plugin & Firefox extension`
- `Formal models (TLA+)`
- `Formal proofs (Kani)`
- `Desktop shell (Linux GTK)`
- `Docker image build smoke`
- `Playwright visual smoke`

Advisory / scheduled checks:
- `Python dependency audit (pip-audit)`
- `Rust dependency audit (cargo-audit)`
- `npm dependency audit`
- `Nightly Real-Model RAG Eval`

## Honest Limitations

- Branch-protection rules live in GitHub repository settings rather than workflow files.
- macOS runners use ad-hoc signing when all Apple signing and notarization
  secrets are unset. Partial configuration fails the build. Developer ID
  builds verify the DMG signature, the mounted app's hardened runtime, the
  stapled notarization ticket, and Gatekeeper assessment.
- Release tests installation and startup from the packed npm archive on each target. CD checks the signed inventory of hosts and core packages plus checksums for the full bundle. Missing or changed files stop publication. See [Development](DEVELOPMENT.md) for key rotation and cache recovery.
- Dependency audits rely on upstream advisory databases (OSV, npm registry); zero findings means no known advisories rather than formal proof of absence.

CI uses Rust 1.100.0, matching the pinned Docker Rust 1.100 base. Tauri requires Rust 1.92 or newer and dialog 2.9.0 requires 1.94 or newer. Linux desktop CI checks GTK/WebKitGTK linkage and the resolved glib version. The Windows nextest and doctest steps report failures separately.

The Docker builder and runtime use digest-pinned Debian 13 (Trixie) images to match the glibc and libstdc++ ABI used by the native Linux ONNX Runtime build. The builder installs GCC 14 C++ development libraries. Smoke verifies shared-library resolution and the host version command in the final image.

## Changes in 15.8.0

Run `npm ci` in the checkout to generate the OpenAPI schema and types from the Rust contract fragments. Run `npm run frontend:openapi` after editing a contract. Build the Studio assets with `npm run build:assets` before packaging or visual tests. Generated files stay outside Git.


The native llama.cpp parity job disables the upstream unified app (`LLAMA_BUILD_APP=OFF`) because it builds the shared library and completion tool with server and examples disabled. The app otherwise links server/CLI implementation libraries that this prefix deliberately does not build. The prefix cache key changes with this configuration.

The build number and commit are passed from the checked-in pin to CMake explicitly, so a depth-one source checkout reports the verified build rather than commit count one.
