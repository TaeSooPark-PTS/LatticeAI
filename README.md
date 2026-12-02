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

[**Download Lattice AI_15.3.1_aarch64.dmg**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.3.1/Lattice.AI_15.3.1_aarch64.dmg) (Apple Silicon) · [**Windows NSIS (.exe)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.3.1/Lattice.AI_15.3.1_x64-setup.exe) · [**Windows MSI (.msi)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.3.1/Lattice.AI_15.3.1_x64_en-US.msi) · [Setup guide](docs/ONBOARDING.md)

[Browse screenshots](output/release/v15.3.1/SCREENSHOT_INDEX.md)

## What runs locally

The Rust host handles indexing, text and image embeddings, reranking, image captioning, and image generation with ONNX Runtime. Install the matching model assets explicitly (verified with SHA-256) and rebuild old indexes before using the native vector paths. Without a text model, keyword search remains available; missing modality models surface guided 1-click download, verification, and automatic retry through `ActionableErrorDialog`.

The optional Rust harness coordinates model backends, retrieval and memory, sandboxed execution, macOS interaction, IPC and approvals, and evaluation. Code runs only under an enforced OS sandbox: Seatbelt on macOS, bubblewrap with seccomp on Linux, and a Job Object with AppContainer on Windows. If the host cannot enforce one, it refuses the run ([Code Sandbox](docs/SANDBOX.md)). The Python worker covers model loading and selected compute; the Rust host runs search and native ONNX media independently.

## Developer Quick Start

On macOS or Linux, install Git, Rust with Cargo, and your platform's build tools. Start the host in one terminal.

```bash
git clone --branch v15.3.1 https://github.com/TaeSooPark-PTS/LatticeAI.git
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

[First 30 minutes for developers](docs/MINIMAL_MENTAL_MODEL.md) · [Development guide](docs/DEVELOPMENT.md) · [Full documentation](docs/README.md) · [Release notes](docs/releases/RELEASE_NOTES_v15.3.1.md) · [Contributing](CONTRIBUTING.md)

The default [multi-agent runner](docs/MULTI_AGENT_RUNTIME.md) is deterministic and does not call a model.

## Current Release

Current release: **15.3.1 — Native Runtime, Living Studio**. [GitHub Release](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest) · [Release notes](docs/releases/RELEASE_NOTES_v15.3.1.md) · [Changelog](docs/CHANGELOG.md)
