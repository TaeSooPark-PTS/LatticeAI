[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.3.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.3.0.md)

# Lattice AI v15.3.0 — Native Runtime, Living Studio

릴리스 날짜: 2026-12-02

## 주요 변경 사항

- **완전 Rust 네이티브 런타임 및 최소 MLX 전용 Python 워커**: 그래프 추출, 수집 품질 채점, 모델 다운로드(`reqwest` + SHA-256), 모델 카탈로그, 클라우드 LLM 라우팅, 네이티브 음성 인식(`whisper-rs` + `symphonia`), 정밀 PDF·표 파싱(`pdfium-render`, `pdfplumber` 기준 픽스처 동등성 검증 완료)을 `lattice-core`, `lattice-ingest`, `lattice-backends`, `lattice-host`로 완전 이전했습니다. `lattice_brain/`, `scripts/*.py`, 비-MLX Python 모듈을 모두 삭제하고 `latticeai/`와 `rust/fixtures/worker_allowlist.json`을 Apple Silicon MLX 추론·헬스 6개 경로로 축소했으며 유휴 자동 종료 없이 명시적 On/Off로만 제어합니다.
- **전역 하네스 통합 엔진 On/Off**: `EngineController`(`lattice-harness-api`, `lattice-harness`, `lattice-backends`, `lattice-host/src/gateway/harness/engines.rs`)와 `GET /harness/engines`, `POST /harness/engines/{engine}/{on|off}` API를 구현해 5개 엔진(`mlx`, `llama_cpp`, `ort`, `whisper`, `pdfium`)의 상주 메모리 점유량과 명시적 On/Off 토글을 `BrainVitalPill.tsx`, `System.tsx`, `HarnessPanel.tsx`에 통합했습니다.
- **크로스 플랫폼 샌드박스 실행기**: `rust/lattice-sandbox`에 Linux `bwrap` 네임스페이스/seccomp(`LinuxBwrapExecutor`) 및 Windows Job Object/AppContainer(`WindowsJobExecutor`) 백엔드를 추가하고 `platform_executor()`로 macOS `SeatbeltExecutor`와 함께 자동 선택되도록 연결했습니다.
- **`cargo xtask` 검증·릴리스 도구 통합**: `rust/xtask`(`cargo xtask check`, `cargo xtask bump-version`, `cargo xtask release-check`)를 도입하고 CI 워크플로를 `cargo xtask`와 `cargo nextest` 중심으로 정비했습니다.

## 정확한 버전 산출물

- `dist/ltcai-15.3.0-py3-none-any.whl`
- `dist/ltcai-15.3.0.tar.gz`
- `ltcai-15.3.0.tgz`
- `dist/ltcai-15.3.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.3.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.3.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.3.0_x64_en-US.msi`
