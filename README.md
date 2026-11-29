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

[**Download Lattice AI_15.0.2_aarch64.dmg**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/download/v15.0.2/Lattice.AI_15.0.2_aarch64.dmg) (Apple Silicon) · [Setup guide](docs/ONBOARDING.md)

[Browse screenshots](output/release/v15.0.2/SCREENSHOT_INDEX.md)

## Developer Quick Start

On macOS or Linux, install Git, Rust with Cargo, and your platform's build tools. Start the host in one terminal.

```bash
git clone --branch v15.0.2 https://github.com/TaeSooPark-PTS/LatticeAI.git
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

[First 30 minutes for developers](docs/MINIMAL_MENTAL_MODEL.md) · [Development guide](docs/DEVELOPMENT.md) · [Full documentation](docs/README.md) · [Release notes](docs/releases/RELEASE_NOTES_v15.0.2.md) · [Contributing](CONTRIBUTING.md)

The default [multi-agent runner](docs/MULTI_AGENT_RUNTIME.md) is deterministic and does not call a model.

## Current Release

Current release: **15.0.2 — Native Runtime, Living Studio**. [GitHub Release](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest) · [Release notes](docs/releases/RELEASE_NOTES_v15.0.2.md) · [Changelog](docs/CHANGELOG.md)
