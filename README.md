[![English](https://img.shields.io/badge/English-Active-2563eb?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=for-the-badge)](README.ko.md)

# Lattice AI

**Ask your files a question. Open the original source to check the answer.**

Add meeting notes, PDFs, or a project folder to build a searchable library. Lattice AI stores your library on your computer by default, and you can keep using it when you switch AI models.

[Try the app](#try-the-app) · [Developer Quick Start](#developer-quick-start)

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

## Try the app

[**Download for Mac (Apple Silicon)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest#assets) · [Web Studio and setup help](docs/ONBOARDING.md)

1. Open the app and follow setup to download and load a recommended local model. The initial download needs an internet connection.
2. Add a meeting note from **Sources** and ask in chat, “When did we agree to launch?”
3. Select a citation in the answer to see where the date came from.

![Lattice AI chat home with a question box, source suggestions, and recent conversations](output/release/v15.0.0/screenshots/04-brain-chat-home.png)

<details>
<summary>Watch the walkthrough</summary>

![Lattice AI app walkthrough](output/release/v15.0.0/gifs/v15.0.0-living-brain-walkthrough.gif)

[Browse screenshots](output/release/v15.0.0/SCREENSHOT_INDEX.md)

</details>

## Developer Quick Start

**Prerequisites.** macOS or Linux, Git, and a current Rust toolchain with Cargo. Install the platform's C/C++ build tools (Xcode Command Line Tools on macOS, or a C/C++ compiler, `pkg-config`, and OpenSSL development headers on Linux). The first build downloads dependencies. **Keyword search here requires no AI model, API key, Python worker, or frontend build.**

Build the host and start it in a temporary data directory.

```bash
git clone https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" ./rust/target/debug/lattice-host serve \
    --bind 127.0.0.1 --port 14825 --worker-mode disabled --no-jobs
```

Open a second terminal in the same checkout. If the server prints a different port, use it in both commands below.

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword Aurora
```

**Expected result.** Search lists `meeting-notes.md` with “The Aurora launch is on May 12.” Import reports `partial` because this run skips semantic embeddings. Press Ctrl+C in the first terminal to stop the server.

[Develop the full app](docs/DEVELOPMENT.md) · [Find your way around the code](ARCHITECTURE.md)

## Explore when you need more

<details>
<summary>Web Studio, CLI, and extensions</summary>

- [Install and run Web Studio or the CLI](docs/ONBOARDING.md#web-studio-and-cli)
- [VS Code extension](vscode-extension/README.md) · [Browser capture](browser-extension/README.md)

</details>

<details>
<summary>Advanced search, agents, and workflows</summary>

- [Search and the knowledge graph](ARCHITECTURE.md#follow-a-file-through-the-system)
- [Agent runtime](docs/MULTI_AGENT_RUNTIME.md) explains the deterministic default multi-agent runner, which does not call a model. See the [Workflow Studio guide](docs/WORKFLOW_DESIGNER.md) for building and inspecting workflows.

</details>

[Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md) · [MIT license](LICENSE)
