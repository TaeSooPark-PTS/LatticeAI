[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./RELEASE_NOTES_v15.3.0.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.3.0.md)

# Lattice AI v15.3.0 — Native Runtime, Living Studio

Release date: 2026-12-02

## Highlights

- **Full Rust-Native Runtime & MLX-Only Python Worker**: Migrates graph extraction, ingestion quality scoring, model downloads (`reqwest` + SHA-256), model catalog, cloud LLM routing, native ASR (`whisper-rs` + `symphonia`), and precision PDF + table parsing (`pdfium-render`, parity-verified against `pdfplumber` fixtures) into `lattice-core`, `lattice-ingest`, `lattice-backends`, and `lattice-host`. Deletes `lattice_brain/`, `scripts/*.py`, and all non-MLX Python modules, reducing `latticeai/` and `rust/fixtures/worker_allowlist.json` strictly to the 6-route Apple Silicon MLX inference + health worker (`GET /health`, `GET /mlx/sysinfo`, `POST /mlx/load`, `POST /mlx/unload`, `POST /mlx/generate`, `POST /mlx/stream`) with explicit On/Off lifecycle (no idle auto-shutdown).
- **Global Harness Unified Engine On/Off**: Implements `EngineController` (`lattice-harness-api`, `lattice-harness`, `lattice-backends`, `lattice-host/src/gateway/harness/engines.rs`) exposing `GET /harness/engines` and `POST /harness/engines/{engine}/{on|off}` across all 5 managed engines (`mlx`, `llama_cpp`, `ort`, `whisper`, `pdfium`) with live resident memory reporting and bilingual UI toggles in `BrainVitalPill.tsx`, `System.tsx`, and `HarnessPanel.tsx`.
- **Cross-Platform Sandbox Executors**: Adds Linux `bwrap` namespace/seccomp (`LinuxBwrapExecutor`) and Windows Job Object / AppContainer (`WindowsJobExecutor`) backends in `rust/lattice-sandbox`, automatically selected by `platform_executor()` alongside macOS `SeatbeltExecutor`.
- **Consolidated `cargo xtask` Tooling**: Introduces `rust/xtask` (`cargo xtask check`, `cargo xtask bump-version`, `cargo xtask release-check`) and updates CI workflows to use `cargo xtask` and `cargo nextest`.

## Exact-Version Artifacts

- `dist/ltcai-15.3.0-py3-none-any.whl`
- `dist/ltcai-15.3.0.tar.gz`
- `ltcai-15.3.0.tgz`
- `dist/ltcai-15.3.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.3.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.3.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.3.0_x64_en-US.msi`
