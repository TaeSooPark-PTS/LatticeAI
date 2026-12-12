[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.6.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.6.0.md)

# Lattice AI v15.6.0 — Complete Local Studio

릴리스 날짜: 2026-12-12

15.6.0은 Lattice AI의 Rust 로컬 엔진과 웹·데스크톱 작업대 사이의 간극을 메우는 릴리스입니다. **예시로 업무 가르치기(Teach a Task)** 와 **만약에(What-If)** 손익분기점 저작 화면을 Studio UI에 완전 통합했고, 네이티브 문서 파서의 50,000자 절단 상한을 해제하며 순수 Rust `.hwpx`·`.hwp`(5.0) 파서를 도입했습니다. 또한 OS 키체인 기반 클라우드 API 키 설정 UI를 추가하고, 미구현 플레이스홀더 카드를 정리했으며, 멀티 에이전트 실모델 실행, `npm` SHA-256 검증 바이너리 자동 설치, 데스크톱 `4825` 포트 충돌 자동 우회를 완료했습니다.

## 주요 변경 사항

- **Teach a Task & What-If 웹 저작 UI 완성**: `작업 → 레시피 → 가르친 업무` 화면에 `CreateTaskSpecForm`과 `TaskSpecStudio`를 추가하여 `/api/brain/task-specs/*` 9개 엔드포인트를 모두 연결했습니다(필드 정의·초안 생성, 틀린 칸 교정 및 규칙 초안 작성, 시험 사례 실행, `skill.*` 도구 활성화 및 롤백). 또한 `/api/brain/whatif/compute` 및 `/api/brain/whatif/scenarios`에 연결된 `WhatIfPanel`을 도입해 고정소수점 교차 손익분기점, 수량별 비용 순위, 단위/통화 불일치 보류 경고, 시나리오 저장·불러오기를 지원합니다.
- **50,000자 하드캡 해제 및 순수 Rust `.hwpx`/`.hwp` 파서**: 기존 파리티 픽스처(`cells-50000.xlsx`) 호환성을 유지한 채 `native_parse_full` / `native_parse_bytes_full`(`FULL_CONTENT_CHARS = 4,000,000`, `INPUT_LIMIT = 64 MiB`)을 `lattice-ingest` 수집 경로에 연결했고, 폴더 감시 기본 파일 크기 제한(`DEFAULT_MAX_FILE_BYTES`)을 `4 MB`에서 `32 MB`로 상향했습니다. 순수 Rust 기반 `.hwpx`(ZIP+OWPML 문단·구조화 표 추출)와 `.hwp` 5.0(경계 검증 OLE2/CFB + raw deflate `BodyText/Section*` + `HWPTAG_PARA_TEXT` UTF-16LE 디코딩) 네이티브 파서를 추가했습니다.
- **규칙 일반화·프롬프트 인젝션 방어·실모델 멀티 에이전트·신경망 RAG 평가**: `flag_embedded_instructions`에 제로폭 문자 제거, 전각 ASCII 정규화, 한/영 구조적 지시 우회·역할 탈취 탐지기를 추가하고, `draft_rule_from_correction`이 수치 단위 정규화·ISO 날짜 형식·호칭 제거·소유자 근거 단서 추출을 일반화하도록 개선했습니다. `multi_agent.rs`가 로컬 모델이 로드된 상태에서 `WorkerClient::llm`을 통해 실제 역할별 추론을 수행(미로드·오버라이드 시 결정론적 폴백 유지)하도록 연결했고, `lattice-retrieval-eval`에 사전 계산된 신경망 임베딩 평가 경로(`evaluate_versioned_dataset_retrieval_with_embeddings`)를 추가했습니다.
- **클라우드 API 키 관리 UI & 죽은 카드 정리**: `lattice-chat`에 `POST /api/cloud/config`와 `DELETE /api/cloud/config`를 추가해 OS 키체인(`KeychainSecretStore`) 또는 소유자 전용 `0600` 설정 파일에 키를 안전하게 저장하고 `/models` 연결을 즉시 검증하며, `NetworkBoundaryPanel` 내부에 `CloudProviderConfigForm`을 배치했습니다. `SettingsPanel`에서 제거된 Postgres "확장 모드" 카드를, `AdminPanel`에서 비활성 "비공개 VPC" 카드를 제거했습니다.
- **npm 패키징·VS Code 안내·Tauri 포트 폴백·안전 경계 주석 허용**: 클린 `npm install -g ltcai` 환경에서 GitHub Releases의 플랫폼별 `lattice-host` 바이너리를 SHA-256 검증 후 설치하는 `scripts/postinstall.mjs`를 추가했고, `vscode-extension/README.md`와 `docs/ko/VSCODE_EXTENSION.md`의 구버전 `pip install ltcai` 안내를 수정했습니다. 프로덕션 Tauri 앱이 포트 `4825` 점유 시 CSP/권한에 명시된 제한된 루프백 범위(`127.0.0.1:4825..=4834`)로 안전하게 자동 우회하도록 개선했으며, `scripts/check_no_comments.mjs`와 `AGENTS.md`를 업데이트해 일반 주석 및 린터 억제는 계속 금지하면서 `unsafe` FFI/`seccomp` 안전 경계의 `// SAFETY:` 주석과 Rust `///`·`//!` 공개 문서 주석을 허용했습니다.

## 업그레이드 안내

- `POST /api/cloud/config` 및 `DELETE /api/cloud/config`가 Rust 호스트와 `frontend/openapi.json`·`frontend/src/api/openapi.ts`에 추가되었습니다.
- 프로덕션 데스크톱 앱은 여전히 `http://127.0.0.1:4825`를 우선 사용하며, 해당 포트가 사용 중일 때만 `tauri.conf.json` CSP와 `capabilities/default.json`에 명시된 `4825..=4834` 범위 내에서 자동 전환합니다.
- 기존 `.latticebrain` 아카이브, SQLite 워크스페이스, 고정 파싱 파리티 픽스처와 100% 호환됩니다.

## 정확한 버전 산출물

- `dist/ltcai-15.6.0-py3-none-any.whl`
- `dist/ltcai-15.6.0.tar.gz`
- `ltcai-15.6.0.tgz`
- `dist/ltcai-15.6.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.6.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.6.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.6.0_x64_en-US.msi`
