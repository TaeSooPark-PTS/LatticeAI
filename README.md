[![English](https://img.shields.io/badge/English-Active-2563eb?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=for-the-badge)](README.ko.md)

# Lattice AI

**Ask your files a question. Get an answer with its source. Everything stays on your computer.**

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

![The Lattice AI home screen with its question box](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/en/home.jpg)

## Download

| Apple Silicon Mac | Windows x64 | Command line |
| --- | --- | --- |
| [**DMG**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.1.2/Lattice.AI_16.1.2_aarch64.dmg) | [**Installer**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.1.2/Lattice.AI_16.1.2_x64-setup.exe) · [MSI](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v16.1.2/Lattice.AI_16.1.2_x64_en-US.msi) | `npm install -g ltcai` |
| `Lattice AI_16.1.2_aarch64.dmg` | `Lattice AI_16.1.2_x64-setup.exe` · `Lattice AI_16.1.2_x64_en-US.msi` | Node.js launcher, same app |

New here? The [getting started guide](docs/ONBOARDING.md) takes five minutes.

## What you can do

| | |
| --- | --- |
| **Ask** | Chat over your documents and check every citation at the source |
| **Find** | Search PDF, Word, Excel, PowerPoint, HWP and code, with or without a model |
| **Explore** | Fly through your knowledge in 3D and see what was true on a past day |
| **Teach** | Show one good example and let the app repeat the task |
| **Talk** | Hold a voice conversation or have a meeting written down, without a network |
| **Extend** | Add signed packs that show their rights and run in a sandbox |
| **Trust** | Take back an agent run, encrypt the data folder, stop everything with one press |

| Explore in 3D | Look back in time | Approve changes |
| --- | --- | --- |
| ![The 3D knowledge explorer](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/en/explorer.jpg) | ![The Chronicle screen](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/en/chronicle.jpg) | ![The Review Center](https://raw.githubusercontent.com/TaeSooPark-PTS/LatticeAI/main/docs/images/readme/en/review.jpg) |

What works on which system is in the [feature status](FEATURE_STATUS.md). [Browse all screenshots](output/release/v16.1.2/SCREENSHOT_INDEX.md).

## Developer Quick Start

You need Git, Rust 1.100.0 and your platform's build tools, on macOS or Linux.

**1. Start the host**

```bash
git clone --branch v16.1.2 https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
    --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

**2. In a second terminal, add a file and find it**

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

The result shows `meeting-notes.md`. Next: [your first 30 minutes](docs/MINIMAL_MENTAL_MODEL.md).

The npm launcher ignores the current project's `.env` file. To select a host, set `LATTICEAI_HOST_BIN` to an absolute path in the launching shell. The desktop folder picker lets you select a watched directory. Open the full proposed file before approving an edit.

## Documentation Hub

| Use it | Build on it | Run it | Trust it |
| --- | --- | --- | --- |
| [Getting started](docs/ONBOARDING.md) | [First 30 minutes](docs/MINIMAL_MENTAL_MODEL.md) | [Operations](docs/OPERATIONS.md) | [Security](SECURITY.md) |
| [Feature status](FEATURE_STATUS.md) | [Development guide](docs/DEVELOPMENT.md) | [Public deployment](docs/public-deploy.md) | [Privacy](PRIVACY.md) |
| [Models](docs/MODEL_POLICY.md) | [Architecture](ARCHITECTURE.md) | [Organizations](docs/ENTERPRISE.md) | [Trust model](docs/TRUST_MODEL.md) |
| [Workflows](docs/WORKFLOW_DESIGNER.md) | [What each of the 41 crates does](docs/CRATE_MAP.md) | [Performance](docs/PERFORMANCE.md) | [Code sandbox](docs/SANDBOX.md) |
| [VS Code extension](vscode-extension/README.md) | [Write a pack](plugins/PACKS.md) | [Changelog](docs/CHANGELOG.md) | [Permission modes](docs/PERMISSION_MODE.md) |
| [Roadmap](docs/ROADMAP.md) | [Contributing](CONTRIBUTING.md) | [Release guide](RELEASE.md) | [Third-party licenses](docs/THIRD_PARTY_LICENSES.md) |

[All documents](docs/README.md)

## Current Release

Current release: **16.1.2 — Trusted Local Workspace** · [What is new](docs/releases/RELEASE_NOTES_v16.1.2.md) · [GitHub Release](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest)

Lattice AI 16.1.2 hardens the local workspace and improves memory use. Workspace state is read and written in individual SQLite records; review counts reuse a single snapshot and search avoids redundant scoring buffers. File proposals check exact base content and workspace ownership, cloud requests cannot override the saved local-only policy, and interrupted restores retain recovery material. Korean keyword analysis, model lifecycle, chat context limits, and desktop input and tray behavior are improved. The Brain store remains at format 5. Back up the complete data directory before upgrading. In a model-free synthetic benchmark on an Apple M5 Mac with 32 GiB, the median host physical footprint three seconds after search with 40 pending 200,000-byte proposals fell from 552.9 M to 61.9 M (88.8%). Three runs per build; the empty control was 27.2 M versus 26.8 M. This is not a whole-app, GPU, or low-memory-device measurement.

> **Upgrading from 16.0.0?** Back up the data folder first. The app copies the Brain store before it upgrades it, and 16.0.0 cannot open an upgraded store. [How to go back](docs/releases/RELEASE_NOTES_v16.1.2.md#data-compatibility--rollback)
