[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](RELEASE_NOTES_v15.2.1.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](../ko/releases/RELEASE_NOTES_v15.2.1.md)

# Lattice AI 15.2.1 — Native Runtime, Living Studio

- **Automated Windows NSIS (`.exe`) & MSI (`.msi`) Tauri Installers**: `.github/workflows/release.yml` adds a dedicated `windows-installer` job on `windows-latest` using `src-tauri/tauri.windows.conf.json` to bundle `Lattice AI_15.2.1_x64-setup.exe` and `Lattice AI_15.2.1_x64_en-US.msi` alongside the existing macOS Apple Silicon DMG (`Lattice AI_15.2.1_aarch64.dmg`), VS Code extension (`.vsix`), PyPI wheel/sdist, and npm tarball.
- **Release Staging & Checksum Verification**: `scripts/stage_release_assets.py` and `scripts/validate_release_artifacts.py` now stage, sidecar-hash (`.sha256`), and verify both Windows installer formats inside `SHA256SUMS-15.2.1.txt` before publishing the GitHub Release and chaining `publish.yml`.
- **Synchronized Release Evidence & Documentation**: Regenerated `output/release/v15.2.1` screenshots and walkthrough GIF, aligned all 49 version manifests and OpenAPI artifacts to `15.2.1`, and updated English and Korean release documentation.
