[![English](https://img.shields.io/badge/English-Active-2563eb?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=for-the-badge)](README.ko.md)

# Lattice AI

**Ask your files a question. Explore your knowledge in 3D. Verify every answer at the source.**

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

## Try the app

In Capture, choose **Import quarterly quote examples**. Quote A and the correction PDF go to the current workspace. Quote B stays private. Search by filename without a model, inspect the extraction receipt and table location, or open the **3D Spatial Explorer** to fly through your knowledge communities, save camera bookmarks, and export `.glb` or governed Blender 5.3.1 `.blend` scenes.

[**Download Lattice AI_16.0.0_aarch64.dmg**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.0.0/Lattice.AI_16.0.0_aarch64.dmg) (Apple Silicon) · [**Windows NSIS (.exe)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.0.0/Lattice.AI_16.0.0_x64-setup.exe) · [**Windows MSI (.msi)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.0.0/Lattice.AI_16.0.0_x64_en-US.msi) · [Setup guide](docs/ONBOARDING.md)

[Browse screenshots](output/release/v16.0.0/SCREENSHOT_INDEX.md)

## What runs locally

The Rust host handles indexing, 3D spatial layout and pure-Rust `.glb` export (`lattice-render::spatial::glb`), text and image embeddings, reranking, image captioning, and image generation with ONNX Runtime. Install the matching model assets explicitly (verified with SHA-256) and rebuild old indexes before using the native vector paths. Without a text model, keyword search remains available; missing modality models surface guided 1-click download, verification, and automatic retry through `ActionableErrorDialog`.

The Rust harness is enabled by default (`ExecContext`, `InferenceGateway`, and a sealed `HarnessRouter`) to coordinate model backends, retrieval and memory, sandboxed execution, macOS interaction, IPC and approvals, and evaluation; set `LATTICEAI_LEGACY_INFERENCE=1` only as a temporary rollback switch. Local inference supports `llama.cpp` 1.1.1 (`build 12977`) with hardware-measured `FitPlanner` gating (`POST /models/fit`), **Muse Glimmer 1.5 (30B, Apache 2.0)** with **DFlash-2** speculative decoding (when the running `llama-server` offers `--spec-type draft-dflash2`) and automatic `mmproj` compatibility guard (`MmprojCompatCache`), `ngram-simple` speculative decoding, multimodal **Qwen4 35B A3B** (with automatic Engram SSD lazy offload, split-GGUF shard filtering, and companion `--lora` detection), and Apple Silicon MLX prompt caching (`mlx_lm` and `mlx_vlm` APC). Code execution and optional Blender 5.3.1 `.blend` export run only under an enforced OS sandbox: Seatbelt on macOS, bubblewrap with seccomp on Linux, and a Job Object with AppContainer on Windows. If the host cannot enforce one, it refuses the run ([Code Sandbox](docs/SANDBOX.md)). The Python worker exists only for MLX inference on Apple Silicon and starts only when `LATTICEAI_ENABLE_MLX=1` is set; every other platform runs with zero Python processes. When you unload the last llama.cpp or vLLM model or shut down the host, the host stops the server process it started so memory returns immediately to the system.

## Spatial Intelligence Studio & Teach by Example

- **3D Spatial Explorer & Blender 5.3.1 Pipeline**: Explore deterministic 3D knowledge communities with 7 Blender-sculpted PBR `.glb` assets, 6 camera presets, real-time chat retrieval beams (`event: retrieval_edges` SSE), persistent spatial bookmarks, native `.glb` export, and SHA-256 TOFU-pinned Blender 5.3.1 `.blend` exports (`/api/spatial/*`).
- **Teach Lattice a task**: Show Lattice one good example in **Work → Recipes → Taught tasks** (`/api/brain/task-specs`). Corrections generalize into reviewed rules that activate only after passing trial cases, pin every run to its revision, expose active rules as `skill.*` tools in agents, the harness, and MCP, report unsupported fields as undecided, and block EN/KO embedded document instructions.
- **Exact numbers & What-If**: Grounding normalizes thousands separators, Korean unit multipliers, and accounting negatives into exact decimals, while **What-If** (`/api/brain/whatif`) computes break-even points and rankings and refuses mismatched units or currencies. Native ingestion extracts full-length PDF, DOCX, XLSX, PPTX, HTML, `.hwpx`, and `.hwp` (5.0) files up to 4,000,000 characters, and spreadsheet exports keep exact fixed-point values and an Evidence sheet.

## Developer Quick Start

On macOS or Linux, install Git, Rust with Cargo, and your platform's build tools. Start the host in one terminal.

```bash
git clone --branch v16.0.0 https://github.com/TaeSooPark-PTS/LatticeAI.git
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

[First 30 minutes for developers](docs/MINIMAL_MENTAL_MODEL.md) · [39-Crate Ownership & Impact Map](docs/CRATE_MAP.md) · [Development guide](docs/DEVELOPMENT.md) · [Full documentation](docs/README.md) · [Release notes](docs/releases/RELEASE_NOTES_v16.0.0.md) · [Contributing](CONTRIBUTING.md)

The [multi-agent runner](docs/MULTI_AGENT_RUNTIME.md) executes live role completions when a local model is loaded. Without one, each role reports `unavailable` and the run stops instead of simulating a result; a mock run must be requested explicitly and can never be marked verified.

## Current Release

Current release: **16.0.0 — Spatial Intelligence Studio**. [GitHub Release](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest) · [Release notes](docs/releases/RELEASE_NOTES_v16.0.0.md) · [Changelog](docs/CHANGELOG.md) · [16.0.0 Plan](docs/V16_0_0_PLAN.md)

## Changes in 16.0.0

Lattice AI 16.0.0 introduces **Spatial Intelligence Studio**: a full UI/UX overhaul across all 10 Web Studio screens, a Three.js PBR 3D Knowledge Explorer powered by 7 Blender 5.3.1 procedural `.glb` assets, live chat `event: retrieval_edges` SSE beam tracing, 12 `/api/spatial/*` routes with pure-Rust `.glb` and governed OS-sandboxed Blender 5.3.1 `.blend` exports, native **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** speculative decoding with `POST /models/fit` and `MmprojCompatCache`, and the complete 28-crate ownership & change-impact map ([`docs/CRATE_MAP.md`](docs/CRATE_MAP.md)). Existing Brain data stays on `KG_DB_FORMAT_VERSION = 4` with additive trigger-free spatial tables. Stop the host and back up the complete data directory before upgrading; retain the previous installer and backup for rollback.
