[![English](https://img.shields.io/badge/English-Active-2563eb?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=for-the-badge)](README.ko.md)

# Lattice AI

**Ask questions about the documents and notes on your computer, and see which sources back the answer.** Your library stays on your device by default, and you can keep using it when you switch AI models.

[Try the app](#try-the-app) · [Developer Quick Start](#developer-quick-start)

## Try the App

[**Download for macOS (Apple Silicon)**](https://github.com/TaeSooPark-PTS/LatticeAI/releases/latest)

1. Open Lattice AI and follow the setup prompts to load the recommended local model.
2. Add a set of meeting notes and ask, “What launch date did we decide on?”
3. Open the source cited in the answer to check the decision in the original notes.

[First-run guide](docs/ONBOARDING.md)

<details>
<summary>Watch the app walkthrough</summary>

![v15.0.0 Living Brain walkthrough](output/release/v15.0.0/gifs/v15.0.0-living-brain-walkthrough.gif)

[More screenshots](output/release/v15.0.0/SCREENSHOT_INDEX.md)

</details>

## Developer Quick Start

Run the local server from source, add one Markdown file, and find it by a phrase from its contents. **This keyword search needs no AI model, API key, Python worker, or frontend build.** The first build needs a current Rust toolchain (Cargo), Git, and a network connection to fetch dependencies. On Linux, install `pkg-config` and OpenSSL development headers.

From a terminal on macOS or Linux, build and start the server with a fresh temporary data directory. The example uses port `14825`; keep the server running and use the port it prints if `14825` is already in use.

```bash
git clone https://github.com/TaeSooPark-PTS/LatticeAI.git
cd LatticeAI
cargo build --locked --manifest-path rust/Cargo.toml -p lattice-host &&
  LATTICEAI_DATA_DIR="$(mktemp -d)" \
  ./rust/target/debug/lattice-host serve --port 14825 --worker-mode disabled
```

In a second terminal, from the same checkout, add and search the sample file.

```bash
sample_dir="$(mktemp -d)"
printf '# Release meeting\n\nThe Aurora launch is on May 12.\n' > "$sample_dir/meeting-notes.md"
./rust/target/debug/lattice-host ingest --port 14825 "$sample_dir/meeting-notes.md" &&
  ./rust/target/debug/lattice-host search --port 14825 --mode keyword "Aurora"
```

**Expected result** — The search results list `meeting-notes.md`. Stop the server with Ctrl+C when finished.

When you’re ready to change the code or run the full app from source, continue with the [development guide](docs/DEVELOPMENT.md).

## Dive Deeper

<details>
<summary>Other ways to run and use Lattice AI</summary>

- **Web Studio and CLI** — See the [local setup and operating guide](docs/OPERATIONS.md). For terminal commands and search filters, run `lattice-host --help` or `lattice-host search --help`. Packages are available on [PyPI](https://pypi.org/project/ltcai/) and [npm](https://www.npmjs.com/package/ltcai).
- **Extensions** — The editor extension is on the [VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai) and [Open VSX](https://open-vsx.org/extension/parktaesoo/ltcai). See the [browser extension source](browser-extension/) for browser capture.

</details>

<details>
<summary>Architecture, advanced search, and agents</summary>

- [System architecture](ARCHITECTURE.md) covers the Rust host, ingestion, and search. The [feature matrix](FEATURE_STATUS.md) describes what ships today.
- The [agent harness benchmark](docs/ADAPTIVE_HARNESS_BENCHMARK.md) includes the results, methodology, and reproduction steps.
- [Why Lattice AI](docs/WHY_LATTICE.md), [privacy](PRIVACY.md), and the [trust model](docs/TRUST_MODEL.md) explain local storage, optional cloud use, and approval boundaries.

</details>

## Current Release

The current release is **15.0.0 — Native Runtime, Living Studio**. See the [release notes](docs/releases/RELEASE_NOTES_v15.0.0.md) or the [changelog](docs/CHANGELOG.md).

<details>
<summary>Distribution artifacts and release process</summary>

Expected artifacts for 15.0.0 must use exact filenames:

- `dist/ltcai-15.0.0-py3-none-any.whl`
- `dist/ltcai-15.0.0.tar.gz`
- `ltcai-15.0.0.tgz`
- `dist/ltcai-15.0.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.0_aarch64.dmg`

[Release guide](RELEASE.md) · [CI and release gates](docs/CI_AND_RELEASE_GATES.md)

</details>

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [MIT License](LICENSE)
