[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../CRATE_MAP.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](CRATE_MAP.md)

# Lattice AI 28개 크레이트 역할 및 변경 영향도 가이드

현재 릴리스: **16.0.0 — Spatial Intelligence Studio**.

Lattice AI의 Rust 백엔드는 [`rust/Cargo.toml`](../../rust/Cargo.toml) 아래 **28개 워크스페이스 크레이트**와 별도 데스크톱 셸 크레이트([`src-tauri/Cargo.toml`](../../src-tauri/Cargo.toml))로 구성됩니다. 이 문서는 **각 크레이트가 어떤 역할을 소유하는지**, **어떤 크레이트가 이를 의존하는지**, 그리고 **특정 크레이트를 수정했을 때 어떤 영역이 영향을 받고 무엇을 재검증해야 하는지**를 한눈에 확인할 수 있도록 정리한 16.0.0 기준 지도입니다.

의존성 방향은 [`rust/lattice-xtask/layers.json`](../../rust/lattice-xtask/layers.json)과 `cargo xtask layers`로 강제됩니다(하위 계층은 상위 계층에 의존할 수 없으며, `lattice_harness_api::API_VERSION` 및 `lattice_harness_api as api`를 제외한 크레이트 간 `pub use lattice_*` 재내보내기가 금지됩니다). 런타임·샌드박스·HTTP·태스크 경계는 `cargo xtask harness-boundary`로 검증합니다.

## 6계층 아키텍처

```mermaid
flowchart TB
    L0["L0 기반 및 공용 계약 (8개 크레이트)<br/>harness-api · sys · base · render · text<br/>code-grammar · ipc-proto · model-manifest"]
    L1["L1 저장소 및 보안 정책 (2개 크레이트)<br/>auth · knowledge"]
    L2["L2 핵심 엔진 및 기능 구현 (9개 크레이트)<br/>agent · backends · engine · harness · search<br/>ingest-pipeline · sandbox · computer · ipc"]
    L3["L3 도메인 서비스 및 HTTP 표면 (5개 크레이트)<br/>chat · ingest · retrieval · rag · platform"]
    L4["L4 애플리케이션 호스트 및 에이전트 거버넌스 (2개 크레이트)<br/>platform-agent · host"]
    DEV["Dev 벤치마크 및 검증 도구 (2개 크레이트)<br/>bench · xtask"]

    L4 --> L3
    L4 --> L2
    L3 --> L2
    L3 --> L1
    L2 --> L1
    L2 --> L0
    L1 --> L0
    DEV -.-> L4
```

### 계층 규칙 및 테스트 전용 예외

- **상향 전용 의존 규칙**: 일반 의존성은 `L0 -> L1 -> L2 -> L3 -> L4` 방향만 허용합니다. 같은 계층 내 의존은 비순환이며 `Cargo.toml`에 명시된 경우만 허용합니다.
- **테스트 전용(`dev-dependencies`) 허용 목록** (`layers.json` 고정):
  - `lattice-agent`, `lattice-backends`, `lattice-computer`, `lattice-sandbox` -> `lattice-harness` (하네스 통합·계약 테스트)
  - `lattice-render` -> `lattice-ingest-pipeline` (문서 생성·파싱 왕복 테스트)
- **독립 데스크톱 크레이트 (`src-tauri`)**: 28개 워크스페이스 외부의 Tauri v2 데스크톱 셸로 `lattice-host`를 실행하고 `static/app/` 정적 자산을 제공합니다. `rust-macos`, `tauri-linux-gtk` CI 잡에서 검증합니다.

## 28개 크레이트 전체 요약 및 변경 파급 반경(Blast Radius)

파급 반경은 `dev-dependencies`를 제외하고 해당 크레이트에 직접 또는 전이적으로 의존하는 전체 워크스페이스 크레이트 수입니다.

| 계층 | 크레이트 | 핵심 역할 | 직접 의존 | 직접 참조자 | 전이 파급 반경 | 주요 CI 잡 |
| --- | --- | --- | ---: | ---: | ---: | --- |
| L0 | `lattice-harness-api` | 공용 계약, `ExecContext`, `ActionableError`, 샌드박스·모델 트레이트 | 0 | 17 | **24개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-sys` | OS 하드웨어 프로브, 통합/GPU 메모리 압력, CPU·디스크·프로세스 텔레메트리 | 0 | 5 | **22개 크레이트** | `rust-core`, `rust-macos`, `rust-windows` |
| L0 | `lattice-base` | SQLite 저장소 런타임, `HttpClientSpec`, 메모리 원장, 태스크 등록부, 워커 심 | 2 | 20 | **21개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-ipc-proto` | 로컬 역할 IPC 및 네이티브 엔진 사이드카 와이어 프로토콜 | 2 | 5 | **9개 크레이트** | `rust-runtime`, `rust-windows` |
| L0 | `lattice-code-grammar` | 수집·RAG·샌드박스 검사용 Tree-sitter AST 코드 파싱 | 1 | 4 | **7개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-render` | 순수 Rust 문서·3D 내보내기 (`spatial::glb`, PDF, DOCX, PPTX, XLSX) | 0 | 6 | **7개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-text` | 결정적 LLM 액션 파서, 쓰기 정화, 비신뢰 문서 격리 처리 | 1 | 6 | **7개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-model-manifest` | GGUF·Safetensors 헤더 파서(`muse-glimmer`, `dflash`, `mmproj`), SHA-256 검증 | 1 | 1 | **3개 크레이트** | `rust-core`, `rust-fuzz`, `rust-windows` |
| L1 | `lattice-auth` | 인증/인가, RBAC, CSRF, 설치 토큰, SQLite 감사 로그, 변경 제안 기반 | 2 | 10 | **12개 크레이트** | `rust-core`, `rust-windows` |
| L1 | `lattice-knowledge` | 단일 라이터 `GraphWriter`, SQLite KG 스키마, 공간 원장, 이원 시간 이력 | 1 | 11 | **11개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-search` | BM25F, HNSW, 하이브리드·시간 검색, 3D `graph_layout`, 근거 검증, RAG 평가 | 3 | 6 | **6개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-ipc` | Unix 피어 자격 증명 소켓, Windows 프레임 채널, OS 키체인 비밀 저장소 | 4 | 3 | **5개 크레이트** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L2 | `lattice-agent` | 단일 에이전트 루프, `LoopTrace`, 내구 DAG 저장소, 핸드오프 체크섬, 네이티브 도구 | 5 | 4 | **4개 크레이트** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-ingest-pipeline` | 네이티브 문서 파서(400만 자, HWPX/HWP 5.0/PDF), 청킹, 폴더 감시 증분 동기화 | 3 | 2 | **3개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-backends` | 모델 카탈로그, `llama-server` 수명 주기, `fit_planner`, DFlash-2, `mmproj` 캐시, `/models/fit` | 7 | 2 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-computer` | 네이티브 화면 캡처, 접근성 트리, 입력 제어 및 긴급 중단(Kill Switch) | 1 | 1 | **2개 크레이트** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L2 | `lattice-harness` | `InferenceGateway`, `GovernedSandbox`, 메모리 검토 스테이징, 압축, 평가 게이트 | 2 | 2 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-sandbox` | OS 강제 격리 실행기(macOS Seatbelt, Linux bwrap+seccomp-bpf, Windows AppContainer) | 6 | 1 | **2개 크레이트** | `rust-core`, `rust-macos`, `rust-windows` |
| L2 | `lattice-engine` | 독립 네이티브 추론 엔진 사이드카, 시퀀스, 샘플러, 전문가 캐시 | 3 | 0 | **0개 크레이트** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-platform` | 에이전트 비의존 워크스페이스·관리·공유 라우트, 정적 UI MIME(`.glb`), `.latticebrain` 이식성 | 7 | 2 | **3개 크레이트** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-chat` | 대화 저장소, 근거 기반 채팅 파이프라인, SSE 스트리밍(`event: retrieval_edges`) | 9 | 2 | **2개 크레이트** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-ingest` | 인증된 파일·폴더·브라우저 수집 HTTP 라우트 및 백그라운드 임베딩 큐 | 4 | 1 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L3 | `lattice-rag` | ONNX Runtime 텍스트·이미지 임베딩, 크로스 인코더 재랭킹, 코드 그래프 인덱스 | 5 | 1 | **2개 크레이트** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-retrieval` | 브레인·기억·크로니클·가든·검색 및 3D 지식 그래프 HTTP 라우트 | 5 | 1 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L4 | `lattice-platform-agent` | 에이전트 의존 거버넌스, 도구 표면 투영, MCP 및 자동화 라우트 | 10 | 1 | **2개 크레이트** | `rust-runtime`, `rust-windows` |
| L4 | `lattice-host` | 메인 `lattice-host` 바이너리, CLI, 봉인 `HarnessRouter`, `/api/spatial/*`, Blender 브리지, 슈퍼바이저 | 21 | 1 | **1개 크레이트** | `rust-runtime`, `rust-windows`, `docker-smoke` |
| Dev | `lattice-bench` | 결정적 성능 벤치마크 및 검색 품질 회귀 측정 도구 | 10 | 0 | **0개 크레이트** | `rust-core`, `rust-windows` |
| Dev | `lattice-xtask` | 워크스페이스 아키텍처 가드레일(`layers`, `harness-boundary`, `bump-version`, `check`, `release-check`) | 0 | 0 | **0개 크레이트** | `rust-core` |

## 고파급력 주의 구간 (Top 6 기반 크레이트)

아래 6개 크레이트를 수정할 때는 워크스페이스 전반으로 파급되므로 반드시 `cargo check --workspace --all-targets`와 `cargo test --workspace`를 실행해야 합니다.

1. **`lattice-harness-api` (24개 크레이트)** — `ExecContext`, `ActionableError`, `SandboxProfile`, `SandboxIsolation`, `ModelBackend`의 시그니처 변경은 워크스페이스 거의 전체에 영향을 줍니다.
2. **`lattice-sys` (22개 크레이트)** — 메모리 압력(`MemoryPressure`), GPU 워킹셋 한도, OS 하드웨어 프로브 변경이 `lattice-base::resource`를 거쳐 모델 적합성 판정, 엔진 슬롯, BM25 캐시 전체로 전파됩니다.
3. **`lattice-base` (21개 크레이트)** — `SqliteStore`, `HttpClientSpec`, `MemoryBudgetPlan`, `resource::tasks`, `WorkerSeamClient` 수정은 거의 모든 저장소·네트워크·비동기 태스크 동작에 영향을 줍니다.
4. **`lattice-auth` (12개 크레이트)** — 세션 검증, 워크스페이스 RBAC, CSRF, `constant_time_eq` 변경은 모든 HTTP 라우트와 IPC 신뢰 경계에 영향을 줍니다.
5. **`lattice-knowledge` (11개 크레이트)** — 스키마 변경, `GraphWriter` 메서드, `graph_revision()` 변경은 수집·검색·조회·채팅·공간 API 및 `.latticebrain` 백업/복원 호환성에 직결됩니다.
6. **`lattice-ipc-proto` (9개 크레이트)** — 와이어 프로토콜 변경 시 `lattice-ipc`, `lattice-backends`, `lattice-engine`, `lattice-sandbox`, `lattice-host` 간 호환성을 함께 검증해야 합니다.

---

## 크레이트별 상세 역할 및 변경 영향도

### L0 계층 — 기반 모듈 및 공용 계약

#### `lattice-harness-api`
- **역할**: 외부 워크스페이스 의존성이 없는 최하위 계약 크레이트. `ExecContext`, `CancelHandle`, `ActionableError`/`ActionCode`, `ModelBackend`, `InferenceEvent`, `SandboxProfile`, `SandboxExecutor`, `SandboxIsolation`, `ComputerPort`, 메모리 검토 계약, `API_VERSION`을 정의합니다.
- **직접 의존**: 없음.
- **직접 참조자 (17개)**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-base`, `lattice-bench`, `lattice-chat`, `lattice-computer`, `lattice-engine`, `lattice-harness`, `lattice-host`, `lattice-ipc`, `lattice-ipc-proto`, `lattice-model-manifest`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-sandbox`.
- **전이 파급 반경 (24개 크레이트)**: `lattice-render`, `lattice-sys`, `lattice-xtask`를 제외한 워크스페이스 전체.
- **영향 표면**: 전체 Rust 내부 API, HTTP 오류 JSON 계약(`ActionableError`), 샌드박스 격리 계약, OpenAPI 오류 스키마, 프런트엔드 오류 처리기.
- **수정 시 검증**: `cargo test --workspace`, `cargo xtask layers`.

#### `lattice-sys`
- **역할**: 플랫폼 네이티브 하드웨어 및 OS 텔레메트리(`facts`, `platform`, `bandwidth`, `storage`, `process`, `qos`, `fingerprint`). macOS 통합 메모리 압력, Metal GPU 워킹셋 상한, Windows/Linux RAM·CPU 상태를 측정합니다.
- **직접 의존**: 없음.
- **직접 참조자 (5개)**: `lattice-backends`, `lattice-base`, `lattice-bench`, `lattice-host`, `lattice-platform`.
- **전이 파급 반경 (22개 크레이트)**: `lattice-base`, `lattice-backends`, `lattice-platform`, `lattice-host`에 의존하는 모든 크레이트.
- **영향 표면**: `/models/fit` 실행 가능성 판정, `POST /models/load` 메모리 부족 거부(`fit.refused.memory_busy`), `/host/diagnostics/export`, 엔진 슬롯 예산.
- **수정 시 검증**: `cargo test -p lattice-sys -p lattice-base -p lattice-backends` 및 `rust-macos`·`rust-windows` CI.

#### `lattice-base`
- **역할**: 공용 런타임 코어. SQLite 저장소 풀(`store`), 아웃바운드 정책 기반 HTTP 클라이언트 빌더(`HttpClientSpec`), `WorkerSeamClient::post_idempotent_json`, `MemoryBudgetPlan`, 이름 기반 비동기 태스크·스레드 등록부(`resource::tasks`), 경로 정규화(`paths`), 민감 정보 마스킹(`redact`), JSON/시간 유틸리티를 제공합니다.
- **직접 의존**: `lattice-harness-api`, `lattice-sys`.
- **직접 참조자 (20개)**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-chat`, `lattice-code-grammar`, `lattice-engine`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-ipc-proto`, `lattice-knowledge`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`, `lattice-text`.
- **전이 파급 반경 (21개 크레이트)**: 위 20개 + `lattice-bench`.
- **영향 표면**: 모든 SQLite DB 핸들, 아웃바운드 HTTP 리디렉션·프록시·타임아웃 정책, `/host/metrics` 태스크 지표, 워커 재시도 병합.
- **수정 시 검증**: `cargo test -p lattice-base`, `cargo test --workspace`, `cargo xtask harness-boundary`.

#### `lattice-ipc-proto`
- **역할**: 로컬 역할 IPC 피어, 샌드박스 실행기, 네이티브 엔진 사이드카 간에 공유하는 프레임 메시지 스키마(`engine`)와 파일시스템 유틸리티(`fsutil`).
- **직접 의존**: `lattice-base`, `lattice-harness-api`.
- **직접 참조자 (5개)**: `lattice-backends`, `lattice-engine`, `lattice-host`, `lattice-ipc`, `lattice-sandbox`.
- **전이 파급 반경 (9개 크레이트)**: `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-engine`, `lattice-host`, `lattice-ipc`, `lattice-platform`, `lattice-platform-agent`, `lattice-sandbox`.
- **영향 표면**: 역할 IPC 소켓/파이프 통신, 네이티브 엔진 사이드카 프로토콜, 키체인 비밀 전송.
- **수정 시 검증**: `cargo test -p lattice-ipc-proto -p lattice-ipc -p lattice-engine -p lattice-backends`.

#### `lattice-code-grammar`
- **역할**: 소스 코드 청킹, 저장소 코드 맵 생성, 샌드박스 문법 검사를 위한 Tree-sitter AST 파서(`ast`).
- **직접 의존**: `lattice-base`.
- **직접 참조자 (4개)**: `lattice-ingest-pipeline`, `lattice-platform-agent`, `lattice-rag`, `lattice-sandbox`.
- **전이 파급 반경 (7개 크레이트)**: `lattice-bench`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-platform-agent`, `lattice-rag`, `lattice-sandbox`.
- **영향 표면**: 코드 파일 수집, 저장소 코드 그래프 검색, 에이전트 코드 분석 도구.
- **수정 시 검증**: `cargo test -p lattice-code-grammar -p lattice-ingest-pipeline -p lattice-rag`.

#### `lattice-render`
- **역할**: 외부 런타임 의존성이 없는 순수 Rust 결정적 내보내기 엔진. 16.0.0에 추가된 **3D glTF 2.0 바이너리 인코더(`spatial::glb`)**와 DOCX(`office`), PDF(`pdf`), PPTX(`presentation`), 고정소수점 XLSX(`xlsx`) 생성기를 담당합니다.
- **직접 의존**: 없음 (`dev-dep`: `lattice-ingest-pipeline`).
- **직접 참조자 (6개)**: `lattice-agent`, `lattice-chat`, `lattice-host`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`.
- **전이 파급 반경 (7개 크레이트)**: 위 6개 + `lattice-bench`.
- **영향 표면**: `/api/spatial/exports` 네이티브 `.glb` 생성 및 Blender `.blend` 변환용 입력 GLB, 채팅/에이전트 문서 생성, What-If 엑셀 내보내기.
- **수정 시 검증**: `cargo test -p lattice-render -p lattice-host`.

#### `lattice-text`
- **역할**: 결정적 LLM 출력 파싱(`parse::action::extract_action_details`: think 블록 제거, 코드 펜스 추출, 객체 슬라이싱, 후행 쉼표·Python 리터럴 복구), 프로파일 프로브(`profile`, `probe`), 쓰기 정화(`sanitize`), 비신뢰 문서 경계(`untrusted`), diff 유틸리티(`pydiff`).
- **직접 의존**: `lattice-base`.
- **직접 참조자 (6개)**: `lattice-agent`, `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-platform-agent`, `lattice-sandbox`.
- **전이 파급 반경 (7개 크레이트)**: 위 6개 + `lattice-host`.
- **영향 표면**: 단일 에이전트 도구 호출 파싱 및 `LoopTrace` 복구 기록, 백엔드 프로파일 측정, 채팅 출력 정화, 문서 내 삽입 지시 차단.
- **수정 시 검증**: `cargo test -p lattice-text -p lattice-agent -p lattice-backends`.

#### `lattice-model-manifest`
- **역할**: 모델을 실행하지 않고 안전하게 바이너리 헤더를 검사하는 `gguf`·`safetensors` 파서. 16.0.0에서 **Muse Glimmer 1.5(`muse-glimmer`)**, **DFlash-2 드래프터(`dflash`)**, **`clip.vision.projector_type`(`mmproj`)** 메타데이터 추출을 지원하며 `rust/fuzz` 퍼징 타깃을 제공합니다.
- **직접 의존**: `lattice-harness-api`.
- **직접 참조자 (1개)**: `lattice-backends`.
- **전이 파급 반경 (3개 크레이트)**: `lattice-backends`, `lattice-bench`, `lattice-host`.
- **영향 표면**: `POST /models/fit` 메모리·KV 캐시 계산, GGUF/Safetensors 호환성 검증, `rust-fuzz` CI 잡.
- **수정 시 검증**: `cargo test -p lattice-model-manifest -p lattice-backends`.

---

### L1 계층 — 보안 정책 및 영구 지식 저장소

#### `lattice-auth`
- **역할**: 인증, 세션 쿠키, 설치 토큰, CSRF 검증, 엔터프라이즈 RBAC, 상수 시간 비교(`enterprise::constant_time_eq`), SQLite 감사 로그(`audit_sqlite`), HTTP 오류 응답 규격, 변경 제안 거버넌스 기반.
- **직접 의존**: `lattice-base`, `lattice-harness-api`.
- **직접 참조자 (10개)**: `lattice-agent`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-ipc`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`.
- **전이 파급 반경 (12개 크레이트)**: 위 10개 + `lattice-bench`, `lattice-rag`.
- **영향 표면**: 모든 인증 HTTP 라우트, `/api/spatial/*` 소유자 및 승인 토큰 검증, 검토 센터 승인 흐름, 감사 로그, Docker 인증 스모크 테스트.
- **수정 시 검증**: `cargo test -p lattice-auth -p lattice-platform -p lattice-host`.

#### `lattice-knowledge`
- **역할**: 단일 라이터 `GraphWriter`, SQLite 지식 그래프 스키마(`KG_DB_FORMAT_VERSION = 4`), **16.0.0 추가 공간 테이블(`spatial_bookmarks`, `spatial_export_jobs`) 및 트리거 없는 결정적 `graph_revision(conn)`**, 이원 시간 이력, 엔티티 통합 및 롤백(`rollback_entity_consolidation`), `task_specs`, `whatif_scenarios`, `collection_runs`, 임베딩 레지스트리 소유.
- **직접 의존**: `lattice-base`.
- **직접 참조자 (11개)**: `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-search`.
- **전이 파급 반경 (11개 크레이트)**: 위 11개와 동일.
- **영향 표면**: 라이브 SQLite Brain DB, `.latticebrain` 아카이브 백업/복원 허용 목록(`lattice-platform::portability`), 모든 수집·검색·조회·공간 API.
- **수정 시 검증**: `cargo test -p lattice-knowledge -p lattice-platform -p lattice-retrieval -p lattice-host` (이식성 아카이브 복원 테스트 필수 확인).

---

### L2 계층 — 핵심 엔진, 런타임 및 기능 구현

#### `lattice-agent`
- **역할**: 단일 에이전트 실행 루프, `LoopTrace` 관측, Fail-Closed 검증기(`NEEDS_REVIEW`), `DurableWorkflowStore` 원자적 체크포인트 및 SHA-256 `idempotency_ledger`, `lattice.workflow.handoff.v1` 무결성 검증, 프롬프트 프로필(`standard`/`compact`/`guided`), 네이티브 도구. 상세 구조는 [lattice-agent 구조](crates/lattice-agent-ARCHITECTURE.md) 참고.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-harness-api`, `lattice-render`, `lattice-text` (`dev-dep`: `lattice-harness`).
- **직접 참조자 (4개)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-platform-agent`.
- **전이 파급 반경 (4개 크레이트)**: 위 4개와 동일.
- **영향 표면**: 에이전트 실행, 내구 워크플로우 체크포인트·승인, 검토 센터, MCP 도구, `/agent/*` API.
- **수정 시 검증**: `cargo test -p lattice-agent -p lattice-platform-agent -p lattice-host`.

#### `lattice-backends`
- **역할**: 모델 카탈로그(**Muse Glimmer 1.5 30B Apache 2.0** 포함), 고정 리비전 HF GGUF 번들 선택(`hf_gguf`: primary + `dflash` + `mmproj` + `lora`), **`SpeculativeChoice::DFlash2`와 `CompanionBudget`를 지원하는 `fit_planner`**, **`POST /models/fit` 처리기(`fit_api`)**, **`llama-server` 1.2.0 수명 주기와 `MmprojCompatCache` 1회 텍스트 폴백(`servers/llama.rs`, `llama_mmproj.rs`)**, Ollama·oMLX·Anthropic·OpenAI 호환·MLX 브리지 어댑터, SHA-256 다운로드 검증.
- **직접 의존**: `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-knowledge`, `lattice-model-manifest`, `lattice-sys`, `lattice-text` (`dev-dep`: `lattice-harness`).
- **직접 참조자 (2개)**: `lattice-bench`, `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 위 2개와 동일.
- **영향 표면**: `/models/fit`, `/models/load`, `/models/unload`, `/models/catalog`, `/agent/llm`, 웹 스튜디오 모델/라이브러리(`MuseGlimmerShowcase`, `ModelFitIndicator`, `SpeculativeStatus`), OpenAPI `models_fit.json`.
- **수정 시 검증**: `cargo test -p lattice-backends -p lattice-host`, `npm run frontend:openapi:check`.

#### `lattice-computer`
- **역할**: 네이티브 데스크톱 관찰 및 입력 제어. 화면 캡처(`sck`, `capture`, `png`, `roi_diff`), OS 접근성 트리(`ax`), 입력 전송(`cg_input`, `input`), 전역 단축키 긴급 중단(`kill_switch`), OS 권한 진단(`permissions`).
- **직접 의존**: `lattice-harness-api` (`dev-deps`: `lattice-auth`, `lattice-harness`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: `lattice-bench`, `lattice-host`.
- **영향 표면**: 데스크톱 컴퓨터 제어 도구, macOS 화면 기록·손쉬운 사용 권한 안내, 긴급 중단 안전 보장.
- **수정 시 검증**: `cargo test -p lattice-computer` (`rust-macos`, `rust-windows` CI).

#### `lattice-engine`
- **역할**: 독립 네이티브 추론 엔진 사이드카 바이너리, FFI 백엔드 래퍼(`ffi_backend`), 시퀀스 상태(`sequence`), 문법 제약 샘플러(`grammar`, `sampler`), MoE 전문가 캐시(`expert_cache`).
- **직접 의존**: `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`.
- **직접 참조자 (0개)**: 리프(Leaf) 크레이트(IPC 사이드카 프로토콜로 호출되며 다른 크레이트가 직접 링크하지 않음).
- **전이 파급 반경 (0개 크레이트)**: `lattice-engine` 자체에 국한됩니다(프로토콜 변경 시 `lattice-ipc-proto`·`lattice-backends` 동반 수정 필요).
- **영향 표면**: 네이티브 엔진 사이드카 실행 및 바이너리 빌드.
- **수정 시 검증**: `cargo test -p lattice-engine`.

#### `lattice-harness`
- **역할**: 정책 제어 오케스트레이션 평면. `InferenceGateway`(입장 제어, 안정적 프롬프트 접두사, 샘플링, `OutputGuard` 반복 루프 차단, `InferenceEvent` 링 버퍼), `GatewayFactory`, `GovernedSandbox` 강제 래퍼, `memory_reviews` 스테이징·승인, 컨텍스트 압축, 서킷 브레이커, 평가 게이트를 소유합니다.
- **직접 의존**: `lattice-base`, `lattice-harness-api` (`dev-dep`: `lattice-auth`).
- **직접 참조자 (2개)**: `lattice-bench`, `lattice-host` (외 테스트 전용 4개).
- **전이 파급 반경 (2개 크레이트)**: `lattice-bench`, `lattice-host`.
- **영향 표면**: 관문을 거치는 모든 LLM 호출(`/chat`, `/agent/llm`, `/worker/llm/stream`), 모든 샌드박스 실행(Blender 5.3.1 `.blend` 내보내기 포함), 하네스 메모리 사이드카 DB, `/host/metrics`.
- **수정 시 검증**: `cargo test -p lattice-harness -p lattice-host`, `cargo xtask harness-boundary`.

#### `lattice-ingest-pipeline`
- **역할**: 최대 4,000,000자 순수 Rust 문서 파싱(`.hwpx`, `.hwp` 5.0 OLE2/CFB, PDF, DOCX, PPTX, XLSX, Markdown, 소스 코드), 페이지·표·OCR 출처를 보존하는 구조 기반 청킹, SHA-256 미변경 청크 재사용(`incremental_sync`), 폴더 감시 증분 동기화(`incremental_watch`).
- **직접 의존**: `lattice-base`, `lattice-code-grammar`, `lattice-knowledge`.
- **직접 참조자 (2개)**: `lattice-host`, `lattice-ingest`.
- **전이 파급 반경 (3개 크레이트)**: `lattice-bench`, `lattice-host`, `lattice-ingest`.
- **영향 표면**: 문서 가져오기 품질, 청크 출처 메타데이터, 폴더 감시 동기화, `.hwpx`/`.hwp`/PDF 파싱 정확도.
- **수정 시 검증**: `cargo test -p lattice-ingest-pipeline -p lattice-ingest`.

#### `lattice-ipc`
- **역할**: 로컬 역할 전송 계층(Unix 도메인 소켓 피어 자격 증명 검증, Windows 프로세스 내부 프레임 채널), OS 키체인 비밀 저장소(`keychain`, `secrets`) 및 `0600` 원자적 폴백, 승인·감사 브리지, 마이그레이션 헬퍼.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`.
- **직접 참조자 (3개)**: `lattice-chat`, `lattice-host`, `lattice-platform`.
- **전이 파급 반경 (5개 크레이트)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-platform`, `lattice-platform-agent`.
- **영향 표면**: 클라우드 API 키 저장(`POST/DELETE /api/cloud/config`), 역할 격리 채널, 호스트-워커 비밀 분리.
- **수정 시 검증**: `cargo test -p lattice-ipc -p lattice-platform -p lattice-host` (`rust-macos`, `rust-windows`).

#### `lattice-sandbox`
- **역할**: `SandboxExecutor`의 OS별 강제 격리 구현. macOS Seatbelt(`seatbelt.rs`, `exec_unix.rs`), Linux bubblewrap + seccomp-bpf(`linux_bwrap.rs`, `seccomp.rs`), Windows Job Object + 실행별 AppContainer(`windows_job.rs`, `windows_appcontainer.rs`), `rlimit` 자원 상한, 출력 스풀링, 스냅샷·패치 롤백.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-text` (`dev-dep`: `lattice-harness`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: `lattice-bench`, `lattice-host`.
- **영향 표면**: 코드 실행 도구, **16.0.0 Blender 5.3.1 `.blend` 내보내기 샌드박스**, [코드 샌드박스 규칙](SANDBOX.md) 보안 보증.
- **수정 시 검증**: `cargo test -p lattice-sandbox -p lattice-host` (macOS·Linux·Windows CI 전체 통과 필수).

#### `lattice-search`
- **역할**: 모든 로컬 검색·그래프 지능 엔진. BM25F 키워드 검색(`bm25`), 네이티브 HNSW 벡터 인덱스, 하이브리드 RRF, 이원 시간 순위, 주장 단위 근거 검증(`grounding`), Global GraphRAG 커뮤니티(`communities`), **16.0.0 결정적 3D 공간 레이아웃(`graph_layout`, `LAYOUT_VERSION`, `compute_snapshot_id`, `SpatialScene`, `community_hulls`/`community_index`)**, 문맥 예산 조립, RAG 평가 스위트.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-knowledge`.
- **직접 참조자 (6개)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`.
- **전이 파급 반경 (6개 크레이트)**: 위 6개와 동일.
- **영향 표면**: `/search`, `/knowledge-graph/graph?dim=3d&layout=precomputed`, 3D 탐색기·북마크·내보내기·채팅 `retrieval_edges` 전반의 `snapshot_id` 일관성, 근거 배지, RAG 회귀 게이트.
- **수정 시 검증**: `cargo test -p lattice-search -p lattice-retrieval -p lattice-chat -p lattice-host`.

---

### L3 계층 — 도메인 서비스 및 HTTP 표면

#### `lattice-chat`
- **역할**: 대화 이력 저장(`history`), 근거 기반 RAG 채팅 오케스트레이션(`pipeline`), 클라우드 비밀 파일 유출 차단 경계(`boundary`, `cloud`), **16.0.0 공간 검색 추적 스트리밍(`pipeline/spatial.rs`: `spatial_snapshot_id` 전달 시 `event: retrieval_edges` SSE 송출)**, 의도 분기, 채팅 내 문서 생성.
- **직접 의존**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-harness-api`, `lattice-ipc`, `lattice-knowledge`, `lattice-render`, `lattice-search`, `lattice-text` (`dev-dep`: `lattice-harness`).
- **직접 참조자 (2개)**: `lattice-bench`, `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 위 2개와 동일.
- **영향 표면**: `POST /chat` SSE 계약(`chat.json` OpenAPI), 웹 스튜디오 브레인 채팅 + 3D 지식 탐색기 실시간 검색 빔 시각화, 대화 격리.
- **수정 시 검증**: `cargo test -p lattice-chat -p lattice-host`, `npm run frontend:openapi:check`.

#### `lattice-ingest`
- **역할**: 파일 업로드(`api`), 로컬 폴더 등록·감시 승인(`local_files_api`), 브라우저 확장 캡처(`browser_api`) 인증 HTTP 라우트 및 백그라운드 임베딩·인덱싱 작업 큐(`jobs`, `worker`).
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-ingest-pipeline`, `lattice-knowledge` (`dev-dep`: `lattice-code-grammar`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: `lattice-bench`, `lattice-host`.
- **영향 표면**: 웹 스튜디오 캡처 화면, 브라우저 확장 캡처 API, 백그라운드 임베딩 큐, 감시 폴더 승인 보안.
- **수정 시 검증**: `cargo test -p lattice-ingest -p lattice-host`.

#### `lattice-platform`
- **역할**: 에이전트에 의존하지 않는 워크스페이스·조직·관리·멤버십 라우트, 네트워크 경계 및 클라우드 외부 전송 정책(`network_boundary`), 암호화 `.latticebrain` 백업/복원 및 SQLite 객체 허용 목록(`portability`), 검토 큐 저장소(`review_queue`), 모델 운영 메타데이터, **웹 스튜디오 정적 자산 HTTP 서버(`shell/static_ui/http.rs`: `.glb` -> `model/gltf-binary`, `.gltf` -> `model/gltf+json`)**. 상세 구조는 [lattice-platform 구조](crates/lattice-platform-ARCHITECTURE.md) 참고.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-harness-api`, `lattice-ipc`, `lattice-knowledge`, `lattice-render`, `lattice-sys`.
- **직접 참조자 (2개)**: `lattice-host`, `lattice-platform-agent`.
- **전이 파급 반경 (3개 크레이트)**: `lattice-bench`, `lattice-host`, `lattice-platform-agent`.
- **영향 표면**: 관리자·설정 UI, `.latticebrain` 내보내기/복원 및 롤백 안전성, Three.js `.glb` 정적 자산 서빙, 네트워크 보안 상태.
- **수정 시 검증**: `cargo test -p lattice-platform -p lattice-platform-agent -p lattice-host`.

#### `lattice-rag`
- **역할**: 로컬 ONNX Runtime 모델 실행(`onnx`, `text_models`, `embed`, `rerank`, `image_index`), 공유 벡터 공간 이미지·텍스트 검색 채널(`channels`), 코드 그래프 인덱싱(`code_graph`, `repo_map`), 하이브리드 RRF 점수화(`hybrid`, `rrf`). ML 검색 스택을 Python 워커에서 완전히 분리 유지합니다.
- **직접 의존**: `lattice-base`, `lattice-code-grammar`, `lattice-harness-api`, `lattice-knowledge`, `lattice-search`.
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: `lattice-bench`, `lattice-host`.
- **영향 표면**: 시맨틱 벡터 검색, 크로스 인코더 재랭킹, 이미지 검색 레인, 저장소 코드 그래프 검색, ONNX `EmbeddedSlot` 수명 주기.
- **수정 시 검증**: `cargo test -p lattice-rag -p lattice-host`.

#### `lattice-retrieval`
- **역할**: `lattice-search`와 `lattice-knowledge` 위의 HTTP API 계층. `/knowledge-graph/graph`(**16.0.0 3D `snapshot_id`, `layout_version`, `graph_revision`, `truncated`, `community_index`, `superseded`**), 브레인·업무 명세(`/api/brain/*`), 기억, 크로니클, 가든, 컬렉션, 커맨드 센터, 근거, 검색 라우트를 제공합니다.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-knowledge`, `lattice-render`, `lattice-search`.
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: `lattice-bench`, `lattice-host`.
- **영향 표면**: 웹 스튜디오 브레인, 3D 탐색기, 기억, 크로니클, 업무 가르치기 스튜디오, What-If 패널, 검색 UI, OpenAPI `knowledge_search.json`.
- **수정 시 검증**: `cargo test -p lattice-retrieval -p lattice-host`, `npm run frontend:openapi:check`.

---

### L4 계층 — 애플리케이션 호스트 및 에이전트 거버넌스

#### `lattice-platform-agent`
- **역할**: 에이전트 의존 거버넌스 라우트, 워크스페이스 자동화 트리거, 도구 표면 디스크립터 및 허용 목록 투영(`toolsurface`), MCP 서버 엔드포인트, 변경 제안 검토 통합. 상세 구조는 [lattice-platform-agent 구조](crates/lattice-platform-agent-ARCHITECTURE.md) 참고.
- **직접 의존**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-harness-api`, `lattice-knowledge`, `lattice-platform`, `lattice-render`, `lattice-search`, `lattice-text`.
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: `lattice-bench`, `lattice-host`.
- **영향 표면**: 작업/실행/검토 화면, MCP 도구 카탈로그, 검토 센터 승인, 워크플로우 자동화 스케줄, `models_catalog_replay` 패리티 테스트.
- **수정 시 검증**: `cargo test -p lattice-platform-agent -p lattice-host`.

#### `lattice-host`
- **역할**: 최상위 실행 바이너리(`lattice-host`), CLI(`cli`), 봉인 `HarnessRouter` HTTP 게이트웨이(`gateway`, `exec_layer`), **16.0.0 Spatial Studio API(`gateway/spatial/{mod,exports,blender,export_graph.py}`: 12개 `/api/spatial/*` 라우트, 네이티브 GLB P0 + Blender 5.3.1 강제 샌드박스 TOFU 브리지 P1)**, **`POST /models/fit` 마운트(`worker_gateway/runtime_api.rs`)**, 선택적 Python MLX 워커 슈퍼바이저(`supervisor`), `/host/metrics`, `/host/diagnostics/export`, E2E 통합 테스트 스위트.
- **직접 의존 (21개)**: `lattice-engine`, `lattice-bench`, `lattice-xtask`를 제외한 L0–L4 크레이트 전체.
- **직접 참조자 (1개)**: `lattice-bench`.
- **전이 파급 반경 (1개 크레이트)**: `lattice-bench` (외 다운스트림 패키징: Tauri 데스크톱, npm/PyPI 네이티브 호스트 배포, Docker 이미지).
- **영향 표면**: 전체 HTTP API 표면, CLI, 데스크톱 호스트 구동, Docker 컨테이너 이미지(`docker-smoke`), OpenAPI 조각(`spatial.json`, `models_fit.json` 등).
- **수정 시 검증**: `cargo test -p lattice-host`, `cargo xtask harness-boundary`, `npm run frontend:openapi:check`, `npm run desktop:tauri:check`.

---

### Dev 계층 — 벤치마크 및 아키텍처 가드레일

#### `lattice-bench`
- **역할**: 전체 스택을 대상으로 한 결정적 성능 벤치마크, 지연 시간 예산 및 검색 품질 회귀 측정 스위트.
- **직접 의존 (10개)**: `lattice-agent`, `lattice-backends`, `lattice-chat`, `lattice-harness`, `lattice-harness-api`, `lattice-host`, `lattice-knowledge`, `lattice-search`, `lattice-sys`, `lattice-text` (`dev-deps`: `lattice-auth`, `lattice-base`, `lattice-ingest-pipeline`).
- **직접 참조자 (0개)**: 리프 벤치마크 크레이트.
- **전이 파급 반경 (0개 크레이트)**: 프로덕션 런타임 파급 없음(상위 공개 시그니처 변경 시 벤치마크 동반 갱신 필요).
- **수정 시 검증**: `cargo test -p lattice-bench`.

#### `lattice-xtask`
- **역할**: `cargo xtask <하위명령>`으로 실행하는 저장소 거버넌스 CLI.
  - `layers` — `layers.json` 계층 방향과 크레이트 간 `pub use lattice_*` 재내보내기 금지 검증.
  - `harness-boundary` — R1–R8 런타임·샌드박스·HTTP·태스크 경계 규칙 검증.
  - `bump-version` / `bump-version --check` — 모든 JSON, TOML, Python, Tauri, 확장 매니페스트의 버전 일관성 동기화.
  - `check` / `release-check` — 정적 게이트, `cargo fmt`, `cargo clippy -- -D warnings` 일괄 실행.
  - `move-proof` — 크레이트 간 안전한 코드 이동 검증.
- **직접 의존**: 없음.
- **직접 참조자 (0개)**: 리프 개발 도구 크레이트.
- **전이 파급 반경 (0개 크레이트)**: `rust-core`와 `release.yml`의 CI 통과 여부를 제어합니다.
- **수정 시 검증**: `cargo test -p lattice-xtask && cargo xtask layers && cargo xtask harness-boundary && cargo xtask bump-version --check`.

---

## 16.0.0 기능별 수정 영향도 빠른 조회표

특정 기능을 변경할 때 함께 점검해야 하는 Rust 크레이트, 계약 파일, 프런트엔드/클라이언트 표면입니다.

| 기능 / 하위 시스템 | 담당 Rust 크레이트 | 계약 / 스키마 파일 | 프런트엔드 / 클라이언트 표면 |
| --- | --- | --- | --- |
| **3D 지식 탐색기 및 공간 자산** | `lattice-search` (`graph_layout`), `lattice-retrieval` (`knowledge_graph_api`), `lattice-platform` (`static_ui` `.glb` MIME) | `rust/fixtures/openapi/knowledge_search.json`, `scripts/blender/asset_budget.json` | `frontend/src/features/brain3d/`, `frontend/src/assets/spatial/*.glb` |
| **공간 북마크 및 네이티브 GLB / Blender 5.3.1 내보내기** | `lattice-knowledge` (`spatial_schema`, `spatial`), `lattice-render` (`spatial::glb`), `lattice-sandbox` + `lattice-harness`, `lattice-host` (`gateway/spatial`) | `rust/fixtures/openapi/spatial.json` | `frontend/src/api/spatial.ts`, `BlenderExportStudio.tsx`, `SpatialBookmarksBar.tsx`, `SpatialSettingsPanel.tsx` |
| **실시간 채팅 검색 빔 (`event: retrieval_edges`)** | `lattice-chat` (`pipeline/spatial.rs`), `lattice-search` | `rust/fixtures/openapi/chat.json` | `frontend/src/features/brain3d/`, 브레인 채팅 & 3D 탐색기 |
| **Muse Glimmer 1.5 (30B), DFlash-2, `mmproj` 가드 및 `/models/fit`** | `lattice-model-manifest` (`gguf`), `lattice-sys`, `lattice-backends` (`catalog`, `hf_gguf`, `fit_planner`, `fit_api`, `servers/llama*`), `lattice-host` (`runtime_api`) | `rust/fixtures/openapi/models_fit.json`, `rust/lattice-backends/assets/model_catalog.json` | `frontend/src/api/modelsFit.ts`, `MuseGlimmerShowcase.tsx`, `ModelFitIndicator.tsx`, `SpeculativeStatus.tsx` |
| **지식 그래프, 이원 시간 이력 및 `.latticebrain` 백업** | `lattice-knowledge`, `lattice-platform` (`portability`), `lattice-ingest-pipeline`, `lattice-ingest` | `docs/ko/kg-schema.md` | 캡처, 기억, 크로니클, 설정 백업/복원 |
| **에이전트 루프, 내구 워크플로우 및 검토 센터** | `lattice-text`, `lattice-agent`, `lattice-harness`, `lattice-platform-agent`, `lattice-auth` | `docs/ko/crates/lattice-agent-ARCHITECTURE.md` | 작업/실행/검토 화면, MCP 서버, CLI |
| **데스크톱 앱, VS Code 및 브라우저 확장** | `lattice-host`, `src-tauri` (독립 워크스페이스), `lattice-ingest` (`browser_api`) | `src-tauri/tauri.conf.json`, `vscode-extension/package.json`, `browser-extension/manifest.json` | 데스크톱 DMG/NSIS/MSI, VS Code VSIX, Chrome/Edge 확장 |

## 관련 문서

- [아키텍처 개요](ARCHITECTURE.md)
- [16.0.0 Spatial Intelligence Studio 아키텍처 및 실행 계획](V16_0_0_PLAN.md)
- [개발 가이드](DEVELOPMENT.md)
- [코드 샌드박스 규칙](SANDBOX.md)
- [CI 및 릴리스 게이트](CI_AND_RELEASE_GATES.md)
