[![English](https://img.shields.io/badge/English-Active-2563eb?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=for-the-badge)](README.ko.md)

# Lattice AI

**Ask your files a question. Open the original source to check the answer.**

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

## Try the app

In Capture, choose **Import quarterly quote examples**. Quote A and the correction PDF go to the current workspace. Quote B stays private. Search by filename without a model and inspect the extraction receipt and table location. The correction is a separate document. Check which amount is current before using it in a calculation.

[**Download Lattice AI_15.8.0_aarch64.dmg**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.8.0/Lattice.AI_15.8.0_aarch64.dmg) (Apple Silicon) · [**Windows NSIS (.exe)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.8.0/Lattice.AI_15.8.0_x64-setup.exe) · [**Windows MSI (.msi)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.8.0/Lattice.AI_15.8.0_x64_en-US.msi) · [Setup guide](docs/ONBOARDING.md)

[Browse screenshots](output/release/v15.8.0/SCREENSHOT_INDEX.md)

## What runs locally

The Rust host handles indexing, text and image embeddings, reranking, image captioning, and image generation with ONNX Runtime. Install the matching model assets explicitly (verified with SHA-256) and rebuild old indexes before using the native vector paths. Without a text model, keyword search remains available; missing modality models surface guided 1-click download, verification, and automatic retry through `ActionableErrorDialog`.

The Rust harness is enabled by default (`ExecContext`, `InferenceGateway`, and a sealed `HarnessRouter`) to coordinate model backends, retrieval and memory, sandboxed execution, macOS interaction, IPC and approvals, and evaluation; set `LATTICEAI_LEGACY_INFERENCE=1` only as a temporary rollback switch. Local inference runs on `llama.cpp` 1.1.1 (build 12977) with hardware-measured `FitPlanner` gating, `ngram-simple` speculative decoding, multimodal **Qwen4 35B A3B** (with automatic Engram SSD lazy offload, split-GGUF shard filtering, and companion `--lora` detection), and Apple Silicon MLX prompt caching (`mlx_lm` and `mlx_vlm` APC). Code runs only under an enforced OS sandbox: Seatbelt on macOS, bubblewrap with seccomp on Linux, and a Job Object with AppContainer on Windows. If the host cannot enforce one, it refuses the run ([Code Sandbox](docs/SANDBOX.md)). The Python worker exists only for MLX inference on Apple Silicon and starts only when `LATTICEAI_ENABLE_MLX=1` is set; every other platform runs with zero Python processes. When you unload the last llama.cpp or vLLM model, the host also stops the server process it started, so memory returns to the system.

## Teach Lattice a task

Show Lattice one good example, such as meeting minutes with owners and due dates, and mark the fields its draft got wrong directly in **Work → Recipes → Taught tasks**. Each correction becomes a reviewed rule on a versioned task spec (`/api/brain/task-specs`), with generalized numeric/date/honorific rules and stronger embedded-instruction blocking. A rule activates only after it passes trial cases in the studio, and runs always pin the revision they used, so you can roll back to the previous active revision at any time. A field without a matching source sentence is reported as undecided instead of guessed, and instructions found inside a document can never become a rule. Active rules are also exposed as `skill.*` tools in agents, the harness, and MCP.

Numbers are checked as numbers: `1,200,000`, the same amount written with a Korean ten-thousand unit, and the accounting negative `(50,000)` normalize to exact decimals before grounding, and the built-in **What-If** break-even simulator (`/api/brain/whatif`) computes crossover points, ranks options, refuses mismatched units or currencies, and saves/reloads scenarios. Native document ingestion extracts full-length PDF, DOCX, XLSX, PPTX, HTML, `.hwpx`, and `.hwp` (5.0) files without the legacy 50,000-character truncation cap. Spreadsheet exports keep exact fixed-point values and an Evidence sheet.

## Developer Quick Start

On macOS or Linux, install Git, Rust with Cargo, and your platform's build tools. Start the host in one terminal.

```bash
git clone --branch v15.8.0 https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
    --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

From the same checkout in a second terminal, ingest and search a sample file. The result includes `meeting-notes.md`.

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

## Documentation Hub

[First 30 minutes for developers](docs/MINIMAL_MENTAL_MODEL.md) · [Development guide](docs/DEVELOPMENT.md) · [Full documentation](docs/README.md) · [Release notes](docs/releases/RELEASE_NOTES_v15.8.0.md) · [Contributing](CONTRIBUTING.md)

The [multi-agent runner](docs/MULTI_AGENT_RUNTIME.md) executes live role completions when a local model is loaded. Without one, each role reports `unavailable` and the run stops instead of simulating a result; a mock run must be requested explicitly and can never be marked verified.

## Current Release

Current release: **15.8.0 — Verified Runtime & Studio**. [GitHub Release](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest) · [Release notes](docs/releases/RELEASE_NOTES_v15.8.0.md) · [Changelog](docs/CHANGELOG.md)

## Changes in 15.8.0

Download a diagnostic report in Studio to inspect cache counters and recent redacted logs. Review the report before sharing it. HNSW now locks and updates graphs independently.

Supply a reference passage with the multi-agent goal. The run model receives that passage. The source badge requires the verifier to cite the builder and the local grounding engine to support every detected claim in the builder answer. Check the authenticity of the reference yourself. Missing evidence or conflicting numbers require review.

Enter the input price on an approval card to estimate plan input cost and inspect the planned tool count. In the run inspector, select a trace.v2 file from the same run to replay steps and compare status, attempts and receipt counts with the current checkpoint. Replay executes no tools. Settings shows host reachability and the workspace network mode. Cloud-enabled chat can preview the outgoing context before sending.
