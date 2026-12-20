[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v16.0.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](RELEASE_NOTES_v16.0.0.md)

# v16.0.0 — Spatial Intelligence Studio

2026-12-20

Lattice AI 16.0.0은 워크스페이스를 **Spatial Intelligence Studio**로 전면 업그레이드합니다. 실제 Blender 5.3.1 기반 3D 자산과 강제 샌드박스 `.blend`/`.glb` 장면 내보내기, 웹 스튜디오 전 화면 UI/UX 전면 개편, `llama.cpp` 1.2.0 기반 **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** 투기 디코딩, 그리고 28개 Rust 크레이트 전반의 백엔드-프런트엔드 100% 연동을 제공합니다.

## 주요 변경 사항

- **3D 공간 지식 탐색기 및 Blender 5.3.1 스튜디오 파이프라인**:
  - Blender 5.3.1 스크립트(`scripts/blender/`)로 결정론적으로 생성한 7종의 조각 PBR `.glb` 자산(`brain-core.glb`, `memory-prism.glb`, `community-shell.glb`, `synapse-beacon.glb`, `chronicle-strata.glb`, `source-capsule.glb`, `knowledge-node.glb`, 총 588 KiB)을 내장하고 `lattice-platform`에서 `model/gltf-binary` MIME 타입으로 제공합니다.
  - Three.js PBR/PMREM 공간 엔진(`frontend/src/features/brain3d/`)으로 6종 카메라 프리셋, `community_index`로 정렬된 커뮤니티 헐, `event: retrieval_edges` SSE 기반 실시간 채팅 검색 빔 시각화(`lattice-chat`), 공간 북마크(`spatial_bookmarks`), `409 snapshot_stale` 자동 무효화를 구현했습니다.
  - `lattice-host`에 12개 `/api/spatial/*` 엔드포인트를 마운트했습니다: 외부 의존성 없는 순수 Rust glTF 2.0 바이너리 내보내기(`lattice-render::spatial::glb`, P0)와 SHA-256 TOFU 고정·상수 시간 승인 토큰·OS 강제 샌드박스(`GovernedSandbox`: macOS Seatbelt / Linux bubblewrap+seccomp / Windows AppContainer)를 거치는 옵트인 **Blender 5.3.1 `.blend` 내보내기**(P1)를 제공합니다.
- **웹 스튜디오 전 화면 UI/UX 전면 개편 및 백엔드-프런트엔드 100% 패리티**:
  - `SpatialShell`, 다크/라이트 공간 디자인 토큰(WCAG 대비 >= 4.5:1)을 도입하고 브레인, 3D 탐색기, 캡처, 기억, 크로니클, 모델/라이브러리, 작업/실행/검토, 시스템/설정, 온보딩, 커맨드 팔레트 등 10개 전체 화면을 개편했습니다. 동시에 Vitest 100% 커버리지(문장·분기·함수·줄)와 150 KiB 초기 JS gzip 번들 예산을 유지합니다.
  - `/api/spatial/*` 전체(SSE `GET /api/spatial/exports/{job_id}/events` 및 폴링 폴백, 북마크 생성/수정/삭제, 내보내기 승인/거절 포함)와 `POST /models/fit`을 OpenAPI 조각(`spatial.json`, `models_fit.json`, `chat.json`, `knowledge_search.json`)과 100% 동기화했습니다.
- **Muse Glimmer 1.5 (30B, Apache 2.0) 및 DFlash-2 투기 디코딩**:
  - `model_catalog.json`에 고정 리비전·SHA-256 검증 `llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF`(메인 Q4_K 가중치, `dflash` 드래프터, `mmproj` 프로젝터)를 추가하고 `lattice-model-manifest`에 `muse-glimmer`, `dflash`, `clip.vision.projector_type` GGUF 헤더 파싱을 구현했습니다.
  - `lattice-backends`에 `SpeculativeChoice::DFlash2`(`--spec-type draft-dflash2`), `CompanionBudget` 메모리 계산, 다운로드 없는 읽기 전용 `POST /models/fit` 적합성 조회, 프로젝터 미지원 엔진 빌드에서의 `MmprojCompatCache` 1회 자동 텍스트 폴백, Python 워커 없이도 `NativeRuntime`과 직접 연동되는 `ChatWorker`, 모델 언로드 및 호스트 종료 시 `llama-server` 프로세스 완전 회수를 구현했습니다.
- **28개 크레이트 역할 및 변경 영향도 문서**:
  - 각 Rust 워크스페이스 크레이트의 계층, 소유 책임, 직접/전이 파급 반경(Blast Radius), 영향 표면 및 CI 검증 대상을 정리한 한/영 아키텍처 지도([`docs/ko/CRATE_MAP.md`](../CRATE_MAP.md) · [English](../../CRATE_MAP.md))를 추가했습니다.

## 데이터 호환성 및 롤백

- SQLite `KG_DB_FORMAT_VERSION`은 `4`를 유지합니다. 새로 추가된 `spatial_bookmarks`와 `spatial_export_jobs` 테이블은 순수 추가형이며 트리거를 사용하지 않고 결정적 `graph_revision(conn)`을 사용하므로 `.latticebrain` 백업/복원과 완벽히 호환됩니다.
- 업그레이드 전에 `lattice-host`를 종료하고 전체 데이터 디렉터리를 백업하며, 롤백을 위해 이전 `15.9.0` 설치 파일과 백업을 보관하세요.

## 소스 빌드 및 검증

소스에서 빌드하려면 Python 3.11+, Node.js 22.12+, Rust 1.100.0 및 플랫폼 빌드 도구가 필요합니다(Blender 5.3.1은 3D 자산 재빌드 또는 샌드박스 `.blend` 내보내기 시 선택 사항입니다). 체크아웃에서 `npm ci`, `npm run frontend:openapi`, `npm run build:assets`를 실행하세요.

CI는 28개 Rust 크레이트, 데스크톱 셸, 퍼징, 프런트엔드(100% 커버리지 및 번들 예산), Python 워커 계약, 확장 프로그램, Playwright 시각 스모크를 검증합니다. 릴리스는 통과한 PR 트리에만 태그를 부여하며 CD가 태그 트리를 독립 검증한 뒤 배포합니다.
