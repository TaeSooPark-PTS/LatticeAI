[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.2.1.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](RELEASE_NOTES_v15.2.1.md)

# Lattice AI 15.2.1 — Native Runtime, Living Studio

- **자동화된 Windows NSIS(`.exe`) 및 MSI(`.msi`) Tauri 설치 관리자**: `.github/workflows/release.yml`에 `src-tauri/tauri.windows.conf.json` 기반의 `windows-installer`(`windows-latest`) 작업을 추가해 기존 macOS Apple Silicon DMG(`Lattice AI_15.2.1_aarch64.dmg`), VS Code 확장(`.vsix`), PyPI 휠/sdist, npm 패키지와 함께 `Lattice AI_15.2.1_x64-setup.exe`와 `Lattice AI_15.2.1_x64_en-US.msi`를 자동 빌드·첨부합니다.
- **릴리스 스테이징 및 체크섬 검증 강화**: `scripts/stage_release_assets.py`와 `scripts/validate_release_artifacts.py`가 두 Windows 설치 관리자 산출물의 `.sha256` 사이드카와 `SHA256SUMS-15.2.1.txt` 무결성을 검증한 뒤 GitHub 릴리스 게시 및 `publish.yml` 체인을 실행합니다.
- **릴리스 증빙 및 문서 동기화**: `output/release/v15.2.1` 스크린샷·워크스루 GIF를 재생성하고 49개 버전 매니페스트 및 OpenAPI 산출물을 `15.2.1`로 맞췄으며 영문·국문 릴리스 문서를 갱신했습니다.
