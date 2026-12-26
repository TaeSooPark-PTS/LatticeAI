[![English](https://img.shields.io/badge/English-English-475569?style=flat-square)](../V16_0_0_PLAN.md) [![한국어](https://img.shields.io/badge/한국어-Active-2563eb?style=flat-square)](./V16_0_0_PLAN.md)

# LatticeAI 16.0.0 — Spatial Intelligence Studio 3자 합의 방향성 및 실시간 진행 기록

> **문서 성격**: Gemini Neon(오케스트레이터), Claude Code CLI Opus 5.5 Extra(Safe Plan + Code Mode), Codex CLI GPT 6.3 Astra High 3자 협의회의 공식 합의 산출물 겸 실시간 구현 추적 문서입니다.
> **기준 커밋**: `151aa0cf` (`v15.9.0 — Lean 28-Crate Core & Native Engine`) → 목표 **v16.0.0 — Spatial Intelligence Studio**
> **작성·갱신 일시**: 2026-12-20 (KST)

---

## 1. 3자 협의회 구성 및 협의 경과

| 참여 모델 | 역할 | 1~2차 협의 설정 | 구현 단계 설정 |
| --- | --- | --- | --- |
| **Gemini Neon (XHigh)** | 총괄 오케스트레이터·실측 검증·통합·문서·릴리스 | 오케스트레이션 및 환경 실측 | 중간 조율·충돌 방지·쿼터 페일오버·최종 검증 |
| **Claude Code CLI (`claude-opus-5-5`)** | 백엔드·SQLite DB·모델 런타임·샌드박스·OpenAPI 리드 | `--effort xhigh --permission-mode plan` + Code Mode | `--effort medium` Safe Mode + Code Mode |
| **Codex CLI (`gpt-6.3-astra`)** | Blender 5.3.1 3D 자산·Three.js PBR·전면 UI/UX 리드 | `model_reasoning_effort="high"` (`read-only`) | `model_reasoning_effort="medium"` (`workspace-write`) |

### 협의 라운드 요약
1. **사전 환경·코드 실측 (Gemini Neon)**:
   - Apple M5 / 32 GB 통합 메모리 / 여유 디스크 532 GB 확인.
   - **Blender 5.3.1** 설치 완료 (`/Applications/Blender.app/Contents/MacOS/Blender`, `/opt/homebrew/bin/blender`).
   - 고정 엔진: **`llama.cpp 1.1.1` (`build 12977`, commit `1579b0254`)**. 기준은 `rust/lattice-backends/data/llama_server_pin.json`. 아래 DFlash-2와 `mmproj` 실측은 `--spec-type draft-dflash2`를 제공하는 별도 설치 `llama.cpp 1.2.0`에서 진행했으며, 고정 빌드에서는 다시 측정하지 않음.
   - **Muse Glimmer 1.5 (30B, Apache 2.0)** 공식 GGUF 3종을 LatticeAI 네이티브 경로(`~/.ltcai/hf-models/meta-models__Muse-Glimmer-1.5-30B-GGUF/revisions/916bf4e6737f6e99751310a7d4c569f21da516aa/`)에 다운로드 및 SHA-256 검증 완료.
   - M5 실기 추론 실측: `Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf` + `dflash-Muse-Glimmer-1.5-30B-INT4-Q4_K.gguf`(`--spec-type draft-dflash2`) 조합이 **프롬프트 75.41 tok/s, 생성 16.51 tok/s, DFlash-2 수락률 78.30%(평균 길이 3.31)** 로 정상 동작함을 확인.
   - 중요 실측 발견: `mmproj-Muse-Glimmer-1.5-30B-INT4.gguf`는 `llama.cpp 1.2.0`에서 `mtmd_init_from_file: error: load_hparams: unknown projector type: muse-glimmer-1.5`(GGUF 헤더 키 `clip.vision.projector_type = "muse-glimmer-1.5"`)를 반환하므로, 백엔드에서 `mmproj` 호환성 가드와 1회 자동 텍스트 폴백이 필수임을 실증.
2. **Round 1 — GPT 6.3 Astra High**:
   - `16.0.0 — Spatial Intelligence Studio` 비전, 전체 10개 화면 전면 개편(`SpatialRail` + `WorkspaceHeader` + `SpatialStage` + `InspectorDrawer` + `FloatingCommandDock` + `ContextToolbar`), Blender 5.3.1 7종 PBR `.glb` 조형물 + 동적 `.blend`/`.glb` 내보내기, Three.js PBR/PMREM/체적광/카메라 프리셋, Rust `dim=3d` 미연결 버그 발견 및 초기 JS 134.75 KiB(예산 150 KiB) 번들 보호 전략 제안.
3. **Round 1 + 교차 검토 — Claude Opus 5.5 Extra**:
   - GPT 제안을 실제 28-크레이트 코드 기준으로 검증(`fit_planner.rs`, `llama_server/args.rs`, `hf.rs`, `seatbelt.rs`, `view.rs`, `schema.rs`, `archive.rs`).
   - 핵심 보완: ① `.glb` 동적 내보내기는 순수 Rust 결정적 인코더(P0)로, Blender `.blend` 내보내기는 `GovernedSandbox` + TOFU 승인 기반(P1)으로 이원화, ② `community_id: string` 유지 + `community_index: u32` 추가, ③ `SpeculativeChoice::DFlash2`의 `#[serde(rename = "dflash2")]` 직렬화 함정 방지, ④ `MmprojCompatCache` 및 조기 자식 종료 감지, ⑤ `spatial_bookmarks` + `spatial_export_jobs` additive SQLite 테이블(`KG_DB_FORMAT_VERSION = 4` 유지로 15.9.0 롤백 보장), ⑥ 무텍스처 PBR GLB로 CSP `img-src blob:` 예외 제거.
   - (참고: Gemini Neon이 `rust/lattice-platform/src/shell/static_ui/http.rs` 실존을 직접 확인해 MIME 표 위치를 확정.)
4. **Round 2 — GPT 6.3 Astra High 최종 합의 (5/5 만장일치 승인)**:
   - 5개 협의회 결정사항 전원 승인, Frontend ↔ Backend API 계약·에셋 예산·Wave 분담 및 인수 조건 최종 확정(**GO FOR IMPLEMENTATION**).

---

## 2. 5대 핵심 합의 결정사항

| 번호 | 결정 항목 | 3자 최종 합의 | 근거 및 가드레일 |
| --- | --- | --- | --- |
| **D1** | 동적 3D 내보내기 이원화 | **P0**: 순수 Rust 결정적 `.glb` 인코더 (`lattice-render::spatial::glb`) / **P1**: Blender 5.3.1 `.blend` 내보내기 (`spatial.blender_export` 플래그, 기본 `false`, 소유자 TOFU 승인 + `GovernedSandbox` 필수) | Blender 미설치 OS·CI에서도 3D 내보내기 100% 동작; Blender 실행 시 네트워크/파일시스템/프로세스 격리 강제 |
| **D2** | 3D 그래프 스키마 및 호환성 | `GET /knowledge-graph/graph?layout=precomputed&dim=3d&limit=500` 기존 `community_id: string` 유지 + `community_index`, `snapshot_id`, `layout_version`, `graph_revision`, `truncated`, 명시적 `superseded` 추가 | 기존 2D 및 15.9.0 클라이언트 호환 유지; `layout3d.rs`의 hull 순번과 `community_index` 일치 보장 |
| **D3** | Muse Glimmer 1.5 (30B) 통합 | `model_catalog.json` 공식 등재(`recommended_default: false`, `context_cap_tokens: 1048576`, Balanced 기본 `32768`), `SpeculativeChoice::DFlash2` (`"dflash2"`), `GgufSelection` 자동 `dflash-` 페어링, `MmprojCompatCache` 텍스트 폴백, 무다운로드 `POST /models/fit` | 32 GB M5에서 실측 16.5 tok/s + 78.3% 수락률; `llama.cpp 1.2.0` mmproj 미지원으로 인한 부팅 크래시 방지; 1M 프리필 시간 경고 표시 |
| **D4** | Blender 5.3.1 정적 3D 자산 | 실제 Blender 5.3.1 `scripts/blender/build_assets.py`로 무텍스처 PBR `.glb` 7종 생성 후 `frontend/src/assets/spatial/`에 `manifest.json`(SHA-256, bytes, triangles)과 함께 커밋(총 ≤ 892 KiB / 913,408 B) | 외부 URI·Draco WASM·비트맵 텍스처 금지로 CSP 무변경; `static_ui/http.rs`에 `"glb" => "model/gltf-binary"` 추가 |
| **D5** | 전면 UI/UX 개편·번들·커버리지 | 전체 화면을 Spatial Intelligence Studio 디자인 시스템으로 전면 재설계; Three.js·GLTFLoader는 모두 `React.lazy` 경계 내부 배치(초기 JS gzip ≤ 140 KiB, 공식 게이트 150 KiB), Vitest 4개 지표 100%, 무주석·한영 i18n·토큰 CSS 엄수 | `No glass`·기존 elevation ladder 준수; WebGL 미지원·`prefers-reduced-motion`에서 모든 핵심 기능 2D/HTML 완전 동작 |

---

## 3. 확정 아키텍처 및 API 계약

### 3.1 백엔드·DB 크레이트 소유권 (28-크레이트 계층 불변)
- **`lattice-model-manifest`**: GGUF 파서 확장 (`muse-glimmer` SWA 패턴 `sliding_window` / `sliding_window_pattern`, `dflash` 아키텍처, `clip.vision.projector_type`).
- **`lattice-backends`**:
  - `data/model_catalog.json`: `llamacpp:meta-models/Muse-Glimmer-1.5-30B-GGUF` (Apache 2.0, 커밋 SHA `916bf4e6737f6e99751310a7d4c569f21da516aa`, 3개 GGUF SHA-256 고정).
  - `runtime/hf.rs`: `GgufSelection { primary, mmproj, dflash, lora }` 및 `companion_dflash()`.
  - `runtime/llama_server/args.rs` & `features.rs`: `Speculative::DFlash2 { model }`, `features.mentions("draft-dflash2")` 검사, `--spec-type draft-dflash2 --spec-draft-model <path>` 출력.
  - `runtime/fit_planner.rs` (+ `fit_planner/speculative.rs`): `SpeculativeChoice::DFlash2` (`#[serde(rename = "dflash2")]`), `CompanionBudget`, 2단계 탐색(DFlash-2 우선 → 불가 시 기존 폴백).
  - `runtime/servers/llama.rs` + `servers/llama_mmproj.rs`: `MmprojCompatCache`, `child.try_wait()` 조기 종료 감지, `unknown projector type` / `mtmd_init_from_file` 감지 시 1회 텍스트 모드 재시도 + `multimodal: { status: "engine_upgrade_required", ... }` 보고.
  - `runtime/fit_api.rs`: 부작용·다운로드 0회 `POST /models/fit`.
- **`lattice-knowledge`**:
  - `graph_write/spatial_schema.rs`: `KG_DB_FORMAT_VERSION = 4` 유지, `spatial_bookmarks` (soft-delete) 및 `spatial_export_jobs` (idempotency unique index) additive DDL + `kg_meta.graph_revision` 단조 증가. 모든 쓰기는 단일 `GraphWriter` 경유.
- **`lattice-search`**: `graph_layout::{LAYOUT_VERSION, snapshot_id(), scene.rs}` — 결정적 `snapshot_id`, `community_index` 매핑 정합화.
- **`lattice-render`**: `spatial/glb.rs` — 순수 Rust 결정적 glTF 2.0 Binary (`.glb`) 인코더 (외부 프로세스 없음, 공유 노드 메시 + 단일 `LINES` 엣지 + 커뮤니티 PBR factor, `extras` 메타).
- **`lattice-retrieval`**: `knowledge_graph_api/view.rs` (`snapshot_id`, `layout_version`, `graph_revision`, `truncated`, `community_index`, `superseded`), `knowledge_graph_api/spatial.rs` (`/api/spatial/bookmarks`, `/api/spatial/capabilities`, `/api/spatial/exports*`), `RetrievalTrace`.
- **`lattice-chat`**: 스트리밍 `POST /chat`에서 검색 완료 직후 `[DONE]` 이전에 `event: retrieval_edges` SSE 발행 (`spatial_snapshot_id` 옵션 지원).
- **`lattice-harness-api` / `lattice-harness` / `lattice-sandbox`**: `ExternalToolProfile` 계약, Blender 5.3.1 고정 경로 탐지·SHA-256 TOFU 승인·`GovernedSandbox` 기반 `.blend` 내보내기 브리지(P1, `spatial.blender_export` 플래그, 기본 비활성).
- **`lattice-platform`**: `shell/static_ui/http.rs`에 `"glb" => "model/gltf-binary"` 추가; `portability/archive_sidecars.rs` `ledger_counts`에 `spatial_bookmarks`, `spatial_export_jobs` 추가 및 복원 시 파일 없는 export 작업 `expired` 재투영.
- **`lattice-host`**: `/models/fit`, `/api/spatial/*` 라우트 마운트 및 OpenAPI fragments (`rust/fixtures/openapi/{knowledge_search,models_misc,chat,spatial,_index}.json`) 동기화.

### 3.2 확정 REST / SSE 계약 요약
1. **Spatial Graph**: `GET /knowledge-graph/graph?layout=precomputed&dim=3d&limit=500`
   - 추가 필드: `snapshot_id`, `layout_version` (`1`), `graph_revision`, `truncated`, `nodes[].community_index`, `nodes[].superseded`, `edges[].superseded`, `community_hulls[].community_index`.
2. **Retrieval Trace SSE** (`POST /chat` `stream:true`, 선택 요청 필드 `spatial_snapshot_id`):
   - `event: retrieval_edges` / `data: {"run_id","snapshot_id","seq","edges":[{"id","from","to","score","hop"}],"final":true}`.
3. **Model Fit**: `POST /models/fit`
   - 요청: `{"model_id","engine","workload","preference","min_context_tokens"?,"pressure_level"?}`
   - 응답 `200`: `{"plan","selection":{"model_id","recommended_default","context_cap_tokens","primary","mmproj","dflash","lora"},"speculative":{"kind"},"multimodal":{"status","projector_type"?,"engine_build"?},"memory":{"model_budget_bytes","estimated_memory_bytes","weights_bytes","drafter_bytes","mmproj_bytes","kv_bytes","headroom_bytes"},"engine":{"kind","version","build","supports_dflash2"}}`.
4. **Spatial Export & Bookmarks**:
   - `GET /api/spatial/capabilities`
   - `POST /api/spatial/exports` (`201` native GLB / `202` Blender BLEND)
   - `GET /api/spatial/exports/{job_id}`, `GET /api/spatial/exports/{job_id}/events`, `POST /api/spatial/exports/{job_id}/approval`, `GET /api/spatial/exports/{job_id}/download`, `DELETE /api/spatial/exports/{job_id}`
   - `GET/POST /api/spatial/bookmarks`, `PATCH/DELETE /api/spatial/bookmarks/{id}`
   - `POST /api/spatial/blender/approval` (소유자 TOFU SHA-256 고정)

### 3.3 Blender 5.3.1 정적 3D 에셋 7종 (`frontend/src/assets/spatial/`)
| 파일 | 조형 역할 | 최대 삼각형 | GLB 상한 |
| --- | --- | ---: | ---: |
| `brain-core.glb` | 좌우 대뇌 반구 조형 + 내부 코어 + 신경 홈 | 18,000 | 480 KiB |
| `memory-prism.glb` | 비대칭 다면 결정 + 내부 층 (Capture/Memory) | 2,400 | 80 KiB |
| `community-shell.glb` | 열린 유기적 리브·군집 경계 셸 | 4,000 | 120 KiB |
| `synapse-beacon.glb` | 중심축 + 동심 링 (Workflow 실행 비콘) | 1,800 | 64 KiB |
| `chronicle-strata.glb` | 시간 지층 단면 (Chronicle 3D) | 3,200 | 96 KiB |
| `source-capsule.glb` | 출처·인용 캡슐 | 900 | 40 KiB |
| `knowledge-node.glb` | 저폴리 `InstancedMesh` 지식 노드 | 160 | 12 KiB |
| **합계** | 무텍스처 PBR + `manifest.json` SHA-256 | **≤ 30,460** | **≤ 892 KiB** |

### 3.4 전면 UI/UX 개편 범위 (10개 전 화면)
- **공통 Spatial Shell (`features/shell/`)**: `SpatialRail`(76px/216px) + `WorkspaceHeader`(56px) + `SpatialStage` + `InspectorDrawer`(360px, 조절 가능) + `FloatingCommandDock` + `ContextToolbar`. 모바일(≤760px) 하단 내비게이션·바텀 시트 및 기존 `data-testid` 100% 보존.
- **토큰 확장 (`styles/tokens.css`)**: `--stage-bg`, `--stage-horizon`, `--trace-active`, `--trace-historical` 및 `--lt-rail-width`, `--lt-inspector-width`, `--lt-dock-width`, `--lt-header-height`, `--lt-stage-radius` 등 다크·라이트 양쪽 토큰 정의(No glass, 4.5:1 대비, `scenePalette.ts`가 Three.js에 동일 토큰 주입).
- **전 화면 재설계**:
  1. **Brain Home & Chat (`#/brain`)**: `BrainSpatialStage` (`brain-core.glb` + 실제 3D 지식 그래프) + `RetrievalPathPanel` + `ActiveModelIndicator` (Muse Glimmer DFlash-2 배지).
  2. **3D Knowledge Explorer (`#/knowledge-graph`)**: 전체 폭 3D PBR Stage + `CommunityLayer` + `SpatialCamera` 6개 프리셋 + `SpatialBookmarksBar` + `BlenderExportStudio` + 2D Cytoscape 전환.
  3. **Capture (`#/capture`)**: `IngestionCrystal` (`memory-prism.glb`) + 통합 파이프라인 진행·권한(private/workspace) 제어.
  4. **Memory (`#/memory`)**: 3단 공간 워크스페이스 (`MemoryWorkspace` + `MemoryInspector` + `source-capsule.glb` 연동).
  5. **Chronicle (`#/chronicle`)**: `TemporalStrata` (`chronicle-strata.glb`) + `ChronicleComparison` + Heatmap/Scrubber 양방향 동기화.
  6. **Models & Library (`#/models`)**: `MuseGlimmerShowcase` + `ModelFitIndicator` (`POST /models/fit` 연동) + `SpeculativeStatus` (DFlash-2 & multimodal 독립 상태 배지) + 원클릭 다운로드·로드.
  7. **Work / Act / Review (`#/review`, `#/workflows`, `#/runs`)**: ReactFlow 유지 + `WorkflowSpatialPreview` (`synapse-beacon.glb`) + 검토 우선 레이아웃.
  8. **System / Settings (`#/settings`)**: 그룹형 좌측 설정 내비게이션 + `SpatialSettingsPanel` (3D 품질, 움직임 감소, Blender 5.3.1 감지·TOFU 승인·샌드박스 진단).
  9. **Onboarding (`ProductFlow`)**: 4단계(`wake` → `login` → `recommend` → `install`) 공간 디자인 개편 + Muse Glimmer 적합성 쇼케이스.
  10. **Command Palette (`⌘K`)**: 카메라 이동·검색 경로 재생·2D/3D 전환·Blender Export Studio 명령 통합.

---

## 4. 작업 분담 및 파일 소유권 (충돌 0 원칙)

| 담당 에이전트 | 소유 파일 영역 | 사용량 소진 시 페일오버 |
| --- | --- | --- |
| **Claude Opus 5.5 Medium** (Safe + Code Mode) | `rust/**`, `rust/fixtures/openapi/**`, `rust/lattice-backends/data/model_catalog.json` | 쿼터 소진 시 GPT 6.3 Astra Medium 또는 Gemini Neon이 인수 |
| **GPT 6.3 Astra Medium** (`workspace-write`) | `scripts/blender/**`, `frontend/src/assets/spatial/**`, `frontend/**`, `tests/visual/**`, `static/sw.js` | 쿼터 소진 시 Claude Opus 5.5 Medium 또는 Gemini Neon이 인수 |
| **Gemini Neon** (오케스트레이터) | `docs/V16_0_0_PLAN.md`, `docs/ko/V16_0_0_PLAN.md`, 버전 16.0.0 동기화, `README*`/`RELEASE*`/`CHANGELOG*`/`FEATURE_STATUS*`/`ARCHITECTURE*`, 전체 게이트·빌드·실측·커밋·푸시 | 전체 파이프라인 조율 및 최종 품질 보증 |

---

## 5. 실시간 진행 상황 로그 (Live Progress Tracker)

### 단계별 체크리스트
- [x] **Phase 0 — 코드베이스 감사 및 환경 구축** (2026-12-20 18:02~18:17 KST)
  - [x] 28-크레이트·프런트엔드·번들·i18n·무주석·문서 게이트 전수 감사
  - [x] **Blender 5.3.1** 설치 및 CLI 검증 (`/Applications/Blender.app/Contents/MacOS/Blender`)
  - [x] 엔진 핀을 **`llama.cpp 1.1.1` (`build 12977`)** 로 유지하고, 별도 설치한 `llama.cpp 1.2.0`에서 `--spec-type draft-dflash2` 지원 확인
  - [x] **Muse Glimmer 1.5 (30B, Apache 2.0)** 공식 GGUF 3종 다운로드 및 SHA-256 3건 검증 완료
  - [x] Apple M5 32 GB 실기 추론 검증 완료 (**75.41 tok/s prompt · 16.51 tok/s eval · DFlash-2 수락률 78.30%**)
- [x] **Phase 1 — 3자 아키텍처 협의회 (Round 1 + 교차 검토 + Round 2 합의)** (2026-12-20 18:02~18:31 KST)
  - [x] GPT 6.3 Astra High Round 1 설계안 완료
  - [x] Claude Opus 5.5 Extra Round 1 설계안 및 GPT 교차 검토 완료
  - [x] GPT 6.3 Astra High Round 2 최종 합의 (5/5 만장일치 승인)
  - [x] 본 합의 문서(`docs/ko/V16_0_0_PLAN.md`, `docs/V16_0_0_PLAN.md`) 작성 완료
- [x] **Wave 1 — 백엔드 핵심 (Claude Opus 5.5 Medium) & Blender 3D 자산/Shell 기반 (GPT 6.3 Astra Medium) 병렬 착수**
  - [x] Claude W1-A (+ Gemini 마무리 검증): Muse Glimmer 1.5 카탈로그·`lattice-model-manifest` SWA/projector 파서·`hf_gguf.rs` `GgufSelection`·`args.rs` `DFlash2`·`fit_planner/`·`llama_mmproj.rs` 폴백·`POST /models/fit` 완료 (186 + 7 tests, clippy `-D warnings`, `xtask layers`, 무주석 통과)
  - [x] Backend W1-B (GPT 6.3 Astra Medium 페일오버 + Gemini 하드닝): 7개 크레이트 40+ 파일 — 트리거 없는 `spatial_schema.rs`(`spatial_bookmarks`, `spatial_export_jobs`, 결정적 `graph_revision`, `KG_DB_FORMAT_VERSION=4`)·`lattice-render::spatial::glb`·`view.rs` 3D 확장·`lattice-chat` `retrieval_edges` SSE 및 워커 없는 네이티브 `ChatWorker` 연동·`/api/spatial/*` 12개 연산 + fail-closed `is_benign_kernel_probe` Blender 5.3.1 Seatbelt 브리지·`static_ui/http.rs` `.glb` MIME·`.latticebrain` 복원·OpenAPI 조각(`models_fit`, `spatial`, `chat`, `knowledge_search`)
  - [x] GPT W1-A: Blender 5.3.1 `scripts/blender/build_assets.py` 작성 및 실제 PBR `.glb` 7종 + `manifest.json` 생성·검증 완료 (총 26,516 삼각형, 588,608 B, 결정적 재빌드·7종 Blender 재임포트·`.blend`/`.glb` 왕복·Ruff·무주석 게이트 전부 통과)
  - [x] GPT W1-B: 디자인 토큰(`tokens.css`)·전면 `SpatialShell` 개편·Three.js PBR/PMREM/GLTFLoader/체적광/6개 카메라 프리셋/커뮤니티 셸/`RetrievalTraceLayer`/`SpatialObjectStage` 완료
- [x] **Wave 2 — 전 화면 16.0.0 UI/UX 완성, OpenAPI 결합 및 백엔드-프런트엔드 100% 패리티**
  - [x] `npm run frontend:openapi` 재생성 및 모든 클라이언트 100% 연결 (`dim=3d`, `retrieval_edges`, `/models/fit`, `/api/spatial/*` 12개 전체 — SSE `exports/{job_id}/events` + 폴링 폴백, 북마크 수정/삭제, 승인/거절, `409 snapshot_stale` 자동 무효화)
  - [x] 10개 전 화면 재설계 + `MuseGlimmerShowcase` + `ModelFitIndicator` + `SpeculativeStatus` + `BlenderExportStudio` + `SpatialBookmarksBar` + `SpatialSettingsPanel` 완료 (**Vitest 2,215/2,215 통과, 4개 커버리지 지표 100%, 초기 JS gzip 136.0 KiB <= 150 KiB**)
- [ ] **Wave 3 — 28개 크레이트 영향도 문서, 버전 16.0.0 범프, 문서·증빙 동기화, 전체 검증, 실기 E2E, PR → CI → 머지 → CD**
  - [x] 28개 크레이트 역할 및 변경 영향도 문서 작성 ([`docs/ko/CRATE_MAP.md`](CRATE_MAP.md) · [`docs/CRATE_MAP.md`](../CRATE_MAP.md))
  - [x] Apple M5 10/10 실기 E2E 검증 완료 (`lattice-host` + 3D 그래프 + 네이티브 `.glb` + macOS Seatbelt Blender 5.3.1 `.blend` 내보내기 91,948 B SHA-256 검증 + `POST /models/fit` + Muse Glimmer 1.5 30B + DFlash-2 실시간 로드·`/chat` SSE `event: retrieval_edges` + `process_released: true` 완전 언로드)
  - [x] 전 매니페스트·잠금 파일 `16.0.0` 범프(`cargo xtask bump-version 16.0.0`) 및 EN/KO 문서 전면 동기화
  - [x] `output/release/v16.0.0/` 릴리스 증빙 캡처 및 Rust(3,716+ 테스트 + Tauri 43 테스트 + clippy `-D warnings` + `xtask release-check`)·프런트엔드(Vitest 2,216/2,216 100% 커버리지, 136.1 KiB gzip)·Playwright 시각 스모크(84/84)·Python·확장·문서 전체 게이트 통과
  - [ ] GitHub PR 생성, PR CI 통과, `main` 머지, `main` CI 통과 및 Release/CD 배포 검증

### 실행 로그
- `2026-12-20 18:31 KST`: 3자 협의회 만장일치 합의 완료. `docs/ko/V16_0_0_PLAN.md` 및 `docs/V16_0_0_PLAN.md` 생성. 이제 Wave 1 병렬 구현(Claude Opus 5.5 Medium + GPT 6.3 Astra Medium)을 시작합니다.
- `2026-12-20 18:40 KST`: **GPT 6.3 Astra Medium Wave 1-A 완료** — Blender 5.3.1 `scripts/blender/` 12개 스크립트 및 PBR `.glb` 7종(`brain-core`, `memory-prism`, `community-shell`, `synapse-beacon`, `chronicle-strata`, `source-capsule`, `knowledge-node`, 합계 588,608 B / 26,516 삼각형) 생성·검증 통과. GPT Wave 1-B(Spatial Shell + Three.js PBR/PMREM/GLTFLoader 엔진) 착수.
- `2026-12-20 18:49 KST`: **Claude Opus 5.5 Medium 5시간 사용량 한도 도달(23:00 KST 초기화)** — Wave 1-A 핵심 구현(`lattice-model-manifest`, `model_catalog.json`, `hf_gguf.rs`, `DFlash2`, `fit_planner/`, `llama_mmproj.rs`, `fit_api.rs`, `runtime_api.rs` `/models/fit`) 99% 완료 상태에서 `runtime_api` 단위 테스트 점검 직전 중단. 사용자 지침에 따라 **잔여 백엔드 마무리 및 Wave 1-B 백엔드(SQLite spatial DB, 순수 Rust GLB, `retrieval_edges`, `/api/spatial/*`, Blender 5.3.1 P1 브리지, `.glb` MIME, OpenAPI)를 GPT 6.3 Astra Medium과 Gemini Neon으로 즉시 인계(페일오버)** 합니다.
- `2026-12-20 18:52 KST`: **Wave 1-A 백엔드 최종 검증 완료** — `runtime_api` 404 테스트 결정화 + `Box<LaunchFailure>` clippy 정리 후 193개 테스트·clippy `-D warnings`·`xtask layers`·무주석 게이트 모두 통과. **GPT 6.3 Astra Medium(페일오버)** 에 **Wave 1-B 백엔드(SQLite spatial 스키마·순수 Rust GLB·3D 그래프 확장·`retrieval_edges` SSE·`/api/spatial/*`·Blender P1 브리지·`.glb` MIME·OpenAPI)** 착수 지시 완료.
- `2026-12-20 18:54 KST`: **GPT 6.3 Astra Medium Wave 1-B 완료** — 디자인 토큰·`SpatialShell`·7종 Blender PBR 자산 연동 Three.js 엔진 구현 완료(2,192/2,192 테스트, 커버리지 100%, 초기 JS gzip 135.8 KiB). 이어서 **Wave 2 전 화면(10개 화면) 전면 UI/UX 개편 + Muse Glimmer 쇼케이스 + Blender Export Studio** 착수.
- `2026-12-20 19:08 KST`: **Backend Wave 1-B 완료 (GPT 6.3 Astra Medium 페일오버)** — 7개 Rust 크레이트 40개 파일 구현 및 `clippy -D warnings`·`xtask layers`·`xtask harness-boundary`·OpenAPI 조합 검증 통과. `.latticebrain` 이식성 허용 목록과 호환되도록 SQLite 트리거를 트리거 없는 결정적 `graph_revision(conn)`으로 교체하고 `models_fit.json` 분리 후 전체 워크스페이스 테스트 3,714/3,714 통과.
- `2026-12-20 19:16 KST`: **Frontend Wave 2 + 백엔드-프런트엔드 100% 패리티 완료 (GPT 6.3 Astra Medium)** — 10개 전 화면 개편 및 `/api/spatial/*`·`POST /models/fit`·SSE 전체 연결 완료 (Vitest 2,215/2,215, 4개 지표 커버리지 100%, 초기 JS gzip 136.0 KiB).
- `2026-12-20 19:37 KST`: **Apple M5 10/10 실기 E2E 및 런타임 하드닝 완료 (Gemini Neon)** — `fit_api`의 외부 `llama-server` 프로브 추가, macOS Seatbelt `(deny default)` 아래에서 Blender 5.3.1이 정상 완료되도록 fail-closed `is_benign_kernel_probe` 적용(`.blend` 91,948 B, SHA-256 일치), 워커 없는 `ChatWorker::with_local_endpoint` ↔ `NativeRuntime` 연결(실시간 Muse Glimmer 1.5 30B + DFlash-2 채팅 및 `event: retrieval_edges` SSE 확인), `::global` 언로드 및 호스트 종료 시 `llama-server` 자동 회수 검증 완료.
- `2026-12-20 19:42 KST`: **28개 크레이트 역할·변경 영향도 가이드 및 `16.0.0` 전면 동기화 완료** — `docs/CRATE_MAP.md`·`docs/ko/CRATE_MAP.md` 작성, 전 매니페스트·잠금 파일 `16.0.0` 범프, 모든 활성 EN/KO 문서 갱신 완료. 릴리스 증빙 캡처, 전체 게이트 검증, GitHub PR·CI·머지·CD 배포 진행 중.
- `2026-12-20 20:36 KST`: **PR #125 CI 안정화 완료** — 최초 실행에서 15/16 체크 통과(Windows·macOS·Linux Rust 전체, Tauri GTK/macOS, Docker, Python 3.11/3.14, Sidecar E2E, 프론트엔드/문서 포함). 유일한 실패였던 Ubuntu SwiftShader Playwright(`tests/visual/v3.home.spec.js:29`)의 `.ritual-full-button:hover { transform: translateY(-1px) }` 하단 1px 포인터 진동 원인을 수정하고 `output/release/v16.0.0/` 증빙(`asset=36c159deb127…`)을 재결합한 뒤 모든 린트·커버리지·문서 게이트를 재검증함.
