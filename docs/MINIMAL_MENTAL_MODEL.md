[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](MINIMAL_MENTAL_MODEL.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](ko/MINIMAL_MENTAL_MODEL.md)

# Lattice AI in your first 30 minutes

Current release: **16.1.0 — Trusted Local Workspace**.

**Goal.** In 30 minutes you have a host that finds your file, Web Studio in the browser, one passing test, and a map of the code. The first Rust build takes the longest, so start it first and read [the five ideas](#five-ideas-to-know) while it runs.

| Minutes | You do | You see |
| --- | --- | --- |
| 0–5 | [Check the tools](#0-5-minutes-check-the-tools) | Four version numbers |
| 5–15 | [Build and start the host](#5-15-minutes-build-and-start-the-host) | Your file in the search result |
| 15–20 | [Open Web Studio](#15-20-minutes-open-web-studio) | The app in your browser |
| 20–30 | [Make a change and test it](#20-30-minutes-make-a-change-and-test-it) | A passing test |

## 0-5 minutes: check the tools

| Tool | Version | Needed for |
| --- | --- | --- |
| Git and a C/C++ compiler (Xcode Command Line Tools, or `build-essential` and CMake) | any recent | Everything |
| Rust | 1.100.0, the version of CI | The host |
| Node.js | 22.12 or newer | Web Studio and the checks |
| Python | 3.11 or newer | The Python checks and the optional MLX worker |

```bash
git --version && rustc --version && node --version && python3 --version
```

## 5-15 minutes: build and start the host

```bash
git clone https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host
LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
  --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

The temporary data folder keeps your own library untouched. In a second terminal, in the same folder:

```bash
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > /tmp/meeting-notes.md
./rust/target/debug/lattice-host ingest --port 14825 /tmp/meeting-notes.md
./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

The search shows `meeting-notes.md`. No model and no Python were needed.

## 15-20 minutes: open Web Studio

Stop the host with Ctrl+C, build the screens and start it again.

```bash
npm ci
npm run build:assets
LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
  --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

The host only lets in a browser that has the access link of this computer. In a second terminal, let it open the app with that link:

```bash
./rust/target/debug/lattice-host open
```

Typing `http://127.0.0.1:14825/app` yourself before that answers `401`. To work on the screens with live reload and with a model, follow [Run Web Studio from source](DEVELOPMENT.md#run-web-studio-from-source).

## 20-30 minutes: make a change and test it

1. Find the code in [Where to change code](../ARCHITECTURE.md#where-to-change-code).
2. Look up its crate in the [crate map](CRATE_MAP.md). It says what the crate owns, who depends on it and which test to run.
3. Run that test and the checks that fail most often:

```bash
cd rust
cargo test -p lattice-search
cargo fmt --all -- --check
cargo xtask layers
cd ..
npm run check:no-comments
npm run docs:check-links
```

| If this happens | Do this |
| --- | --- |
| The port is in use | Use another number in every `--port` |
| `/app` shows no screens | Run `npm run build:assets`, then start the host again |
| `lattice-host` cannot find the server | Give the commands the same `--port` as `serve` |
| `cargo xtask layers` fails | A crate imports from a layer above it. Move the code or pass the value in |
| `check:no-comments` fails | Rename or split the code instead of explaining it in a comment |

Before a pull request, read [Pick the checks for your change](DEVELOPMENT.md#pick-the-checks-for-your-change) and [Contributing](../CONTRIBUTING.md).

## Five ideas to know

### 1. Native Rust Host, Engine, and Optional MLX Worker

Start with `lattice-host` across the 41-crate Rust workspace. The Rust host serves the product API and Web Studio, applies request policy, owns workspace state, runs ONNX Runtime text/image embeddings and reranking, executes native Whisper transcription, and launches local GGUF models through `llama-server` or the opt-in native `lattice-engine` sidecar (`LATTICEAI_NATIVE_ENGINE=1`) via `lattice-backends`. On Apple Silicon, it calls the optional Python `latticeai.worker_app` sidecar over loopback only for MLX inference. The host can ingest documents and run full hybrid search with the Python worker disabled. [Architecture](../ARCHITECTURE.md)

### 2. Single-writer Knowledge Graph

Send graph mutations through `GraphWriter`. The host serializes writes and keeps the committed graph and its derived views in sync. The generation epoch identifies the active graph generation. When a restore or reprojection changes generation, refresh generation-bound state before using it again. [Graph schema](kg-schema.md) · [Subsystems](architecture.md)

### 3. PermissionMode and NetworkBoundary

`PermissionMode` controls what an agent can do in a workspace. The default `strict` gates sensitive actions and stages edits to existing files for review. `trusted` can apply ordinary edits automatically and still gates destructive actions. `bypass` allows destructive workspace actions with audit logging. `NetworkBoundary` independently governs outbound access. It defaults to `local_only`. [Permission modes](PERMISSION_MODE.md) · [Security](../SECURITY.md)

### 4. Proposal-First and Review Center

In `strict` mode, stage edits and deletions of existing user content as proposals. The Review Center shows the proposed change and lets the user approve or reject it. Approval applies the reviewed change. The Review Center also receives agent outcomes that could not be verified. [Trust model](TRUST_MODEL.md)

### 5. Adaptive Agent Harness

The host probes how well the selected model follows the action format and chooses a `standard`, `compact`, or `guided` profile from that result. All profiles use the same tool permissions and outcome verification. The loop trace records model calls, format repairs, tool results, and retries. [Subsystems](architecture.md) · [Harness benchmark](ADAPTIVE_HARNESS_BENCHMARK.md)
