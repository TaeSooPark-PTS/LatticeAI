[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../CRATE_MAP.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](CRATE_MAP.md)

# Lattice AI 41개 크레이트 역할 및 변경 영향도 가이드

현재 릴리스: **16.2.0 — Trusted Local Workspace**.

Lattice AI의 Rust 백엔드는 [`rust/Cargo.toml`](../../rust/Cargo.toml) 아래 **41개 워크스페이스 크레이트**와 별도 데스크톱 셸 크레이트([`src-tauri/Cargo.toml`](../../src-tauri/Cargo.toml))로 구성됩니다. 이 문서는 **각 크레이트가 어떤 역할을 소유하는지**, **어떤 크레이트가 이를 의존하는지**, 그리고 **특정 크레이트를 수정했을 때 어떤 영역이 영향을 받고 무엇을 재검증해야 하는지**를 한눈에 확인할 수 있도록 정리한 16.2.0 기준 지도입니다.

의존성 방향은 [`rust/lattice-xtask/layers.json`](../../rust/lattice-xtask/layers.json)과 `cargo xtask layers`로 강제됩니다(하위 계층은 상위 계층에 의존할 수 없으며, `lattice_harness_api::API_VERSION` 및 `lattice_harness_api as api`를 제외한 크레이트 간 `pub use lattice_*` 재내보내기가 금지됩니다). 런타임·샌드박스·HTTP·태스크 경계는 `cargo xtask harness-boundary`로 검증합니다.

## 6계층 아키텍처

```mermaid
flowchart TB
    L0["L0 기반 및 공용 계약 (11개 크레이트)<br/>harness-api · sys · vault · base · text · store-api<br/>ipc-proto · code-grammar · render · model-manifest<br/>plugin-api"]
    L1["L1 저장소 및 보안 정책 (5개 크레이트)<br/>auth · egress · knowledge · graph-store · control-core"]
    L2["L2 핵심 엔진 및 기능 구현 (14개 크레이트)<br/>search · ipc · agent · desktop-macos · ingest-pipeline<br/>backends · harness · sandbox · engine · sync · inferd<br/>desktop-windows · desktop-linux · plugin-host"]
    L3["L3 도메인 서비스 및 HTTP 표면 (7개 크레이트)<br/>platform · chat · computer<br/>ingest · rag · retrieval · packs"]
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

- **상향 전용 의존 규칙**: 일반 의존성은 `L0 -> L1 -> L2 -> L3 -> L4` 에서 위 계층이 아래 계층을 쓰는 방향만 허용합니다. 같은 계층끼리의 의존은 L0, L4, Dev 안에서만 되고 L1, L2, L3 안에서는 거부됩니다.
- **테스트 전용(`dev-dependencies`) 허용 목록** (`layers.json` 고정):
  - `lattice-agent`, `lattice-backends`, `lattice-computer`, `lattice-sandbox` -> `lattice-harness` (하네스 통합·계약 테스트)
  - `lattice-graph-store` -> `lattice-knowledge`, `lattice-knowledge` -> `lattice-egress` (저장소·추출 일치 테스트)
  - `lattice-render` -> `lattice-ingest-pipeline` (문서 생성·파싱 왕복 테스트)
- **독립 데스크톱 크레이트 (`src-tauri`)**: 41개 크레이트 워크스페이스 밖에 있는 Tauri v2 데스크톱 셸로 `lattice-host`를 실행하고 `static/app/` 정적 자산을 제공합니다. `rust-macos`, `tauri-linux-gtk` CI 잡에서 검증합니다.

## 41개 크레이트 전체 요약 및 변경 파급 반경(Blast Radius)

파급 반경은 `dev-dependencies`를 제외하고 해당 크레이트에 직접 또는 전이적으로 의존하는 전체 워크스페이스 크레이트 수입니다.

| 계층 | 크레이트 | 핵심 역할 | 직접 의존 | 직접 참조자 | 전이 파급 반경 | 주요 CI 잡 |
| --- | --- | --- | ---: | ---: | ---: | --- |
| L0 | `lattice-harness-api` | 공용 계약, `ExecContext`, `ActionableError`, 샌드박스·모델 트레이트 | 0 | 24 | **33개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-sys` | OS 하드웨어 프로브, 통합/GPU 메모리 압력, CPU·디스크·프로세스 텔레메트리 | 0 | 13 | **31개 크레이트** | `rust-core`, `rust-macos`, `rust-windows` |
| L0 | `lattice-base` | SQLite 저장소 런타임과 테이블 소유권, 메모리 원장, 압력 단계, 전력 스케줄러, 태스크 등록부 | 3 | 24 | **24개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-vault` | 암호화한 데이터 폴더의 키: 키 파일, 기기 키 보관함, 복구 코드, 봉인 파일 | 1 | 12 | **25개 크레이트** | `rust-core`, `rust-macos`, `rust-windows` |
| L0 | `lattice-text` | 결정적 LLM 액션 파서, 쓰기 정화, 비신뢰 문서 격리 처리 | 1 | 14 | **18개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-store-api` | 그래프 저장소의 약속: 레코드, 타입이 있는 변경, 에폭, 답변 재사용 규칙(저장 엔진 없음) | 0 | 11 | **15개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-ipc-proto` | 로컬 역할 IPC 및 네이티브 엔진 사이드카 와이어 프로토콜 | 1 | 9 | **19개 크레이트** | `rust-runtime`, `rust-windows` |
| L0 | `lattice-code-grammar` | 수집·RAG·샌드박스 검사용 Tree-sitter AST 코드 파싱 | 1 | 5 | **11개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-render` | 순수 Rust 문서·3D 내보내기 (`spatial::glb`, PDF, DOCX, PPTX, XLSX) | 0 | 6 | **7개 크레이트** | `rust-core`, `rust-windows` |
| L0 | `lattice-model-manifest` | GGUF·Safetensors 헤더 파서(`muse-glimmer`, `dflash`, `mmproj`), SHA-256 검증 | 1 | 1 | **3개 크레이트** | `rust-core`, `rust-fuzz`, `rust-windows` |
| L0 | `lattice-plugin-api` | 팩 계약, 서명된 번들, 투명성 검사, 팩 레지스트리, 플러그인 호스트 클라이언트 | 0 | 5 | **17개 크레이트** | `rust-core`, `rust-windows` |
| L1 | `lattice-auth` | 인증/인가, RBAC, CSRF, 설치 토큰, SQLite 감사 로그, 변경 제안 기반 | 4 | 11 | **14개 크레이트** | `rust-core`, `rust-windows` |
| L1 | `lattice-egress` | 외부 연결을 여는 유일한 크레이트. 용도마다 고정 규칙 하나 | 4 | 12 | **12개 크레이트** | `rust-core`, `rust-windows` |
| L1 | `lattice-knowledge` | 개념 추출, 업무 명세, 가정 분석, 아카이브 한도. 저장은 맡지 않음 | 3 | 9 | **11개 크레이트** | `rust-core`, `rust-windows` |
| L1 | `lattice-graph-store` | 단일 라이터 `GraphWriter`, SQLite 그래프 스키마, 커밋 로그, 범위 제한 읽기, 이력, 복구, 답변 캐시 | 4 | 11 | **11개 크레이트** | `rust-core`, `rust-windows` |
| L1 | `lattice-control-core` | 데스크톱 제어 루프의 판단: 리스, 허가, 프레임 차이, 긴급 중단(네트워크·DB·OS 호출 없음) | 1 | 7 | **10개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-search` | BM25F, HNSW, 하이브리드·시간 검색, 3D `graph_layout`, 근거 검증, RAG 평가 | 8 | 6 | **6개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-ipc` | Unix 피어 자격 증명 소켓, Windows 프레임 채널, OS 키체인 비밀 저장소 | 4 | 3 | **5개 크레이트** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L2 | `lattice-agent` | 단일 에이전트 루프, `LoopTrace`, 내구 DAG 저장소, 핸드오프 체크섬, 네이티브 도구 | 9 | 4 | **4개 크레이트** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-desktop-macos` | 제어 프로세스 뒤의 macOS 데스크톱: 캡처, 접근성, 입력, HUD. 다른 시스템에서는 비어 있음 | 3 | 1 | **3개 크레이트** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L2 | `lattice-desktop-windows` | 제어 프로세스가 쓰는 Windows 연결부: 접근성, 캡처, 입력. 다른 시스템에서는 공용 판단 코드만 빌드 | 3 | 1 | **3개 크레이트** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-desktop-linux` | 제어 프로세스가 쓰는 Linux 연결부: 접근성, 캡처, 입력. 다른 시스템에서는 공용 판단 코드만 빌드 | 3 | 1 | **3개 크레이트** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-ingest-pipeline` | 네이티브 문서 파서(400만 자, HWPX/HWP 5.0/PDF), 청킹, 폴더 감시 증분 동기화 | 7 | 4 | **5개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-backends` | 모델 카탈로그, `llama-server` 수명 주기, `fit_planner`, DFlash-2, `mmproj` 캐시, `/models/fit` | 8 | 2 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-harness` | `InferenceGateway`, `GovernedSandbox`, 메모리 검토 스테이징, 압축, 평가 게이트 | 7 | 2 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-sandbox` | OS 강제 격리 실행기(macOS Seatbelt, Linux bwrap+seccomp-bpf, Windows AppContainer) | 7 | 2 | **3개 크레이트** | `rust-core`, `rust-macos`, `rust-windows` |
| L2 | `lattice-engine` | 독립 네이티브 추론 엔진 사이드카, 시퀀스, 샘플러, 전문가 캐시 | 3 | 0 | **0개 크레이트** | `rust-runtime`, `rust-windows` |
| L2 | `lattice-plugin-host` | WASM 팩을 실행하며 자체 권한이 없는 별도 `lattice-pluginhostd` 프로세스 | 1 | 0 | **0개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-sync` | 기기 간 직접 동기화: 페어링, 암호화 봉투, 편집 복제본, 오프라인 꾸러미, 중계 접속, QUIC 작업 위임 | 4 | 1 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L2 | `lattice-inferd` | 로컬 음성: 음성 감지, 끼어들기, 인식, 합성. 네트워크 연결 없음 | 4 | 1 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L3 | `lattice-platform` | 에이전트 비의존 워크스페이스·관리·공유 라우트, 정적 UI MIME(`.glb`), `.latticebrain` 이식성 | 11 | 2 | **3개 크레이트** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-chat` | 대화 저장소, 근거 기반 채팅 파이프라인, SSE 스트리밍(`event: retrieval_edges`) | 13 | 2 | **2개 크레이트** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-computer` | 네이티브 화면 캡처, 접근성 트리, 입력 제어 및 긴급 중단(Kill Switch) | 8 | 1 | **2개 크레이트** | `rust-runtime`, `rust-macos`, `rust-windows` |
| L3 | `lattice-ingest` | 인증된 파일·폴더·브라우저 수집 HTTP 라우트 및 백그라운드 임베딩 큐 | 9 | 1 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L3 | `lattice-rag` | ONNX Runtime 텍스트·이미지 임베딩, 크로스 인코더 재랭킹, 코드 그래프 인덱스 | 6 | 1 | **2개 크레이트** | `rust-runtime`, `rust-windows` |
| L3 | `lattice-retrieval` | 브레인·기억·크로니클·가든·검색 및 3D 지식 그래프 HTTP 라우트 | 10 | 1 | **2개 크레이트** | `rust-core`, `rust-windows` |
| L3 | `lattice-packs` | 서명된 팩 설치, 샌드박스 실행, 승인 요청, 암호화한 기록 보관 | 4 | 1 | **2개 크레이트** | `rust-core`, `rust-macos`, `rust-windows` |
| L4 | `lattice-platform-agent` | 에이전트 의존 거버넌스, 도구 표면 투영, MCP 및 자동화 라우트 | 14 | 1 | **2개 크레이트** | `rust-runtime`, `rust-windows` |
| L4 | `lattice-host` | 메인 `lattice-host` 바이너리, CLI, 봉인 `HarnessRouter`, `/api/spatial/*`, Blender 브리지, 슈퍼바이저 | 31 | 1 | **1개 크레이트** | `rust-runtime`, `rust-windows`, `docker-smoke` |
| Dev | `lattice-bench` | 결정적 성능 벤치마크 및 검색 품질 회귀 측정 도구 | 12 | 0 | **0개 크레이트** | `rust-core`, `rust-windows` |
| Dev | `lattice-xtask` | 워크스페이스 아키텍처 가드레일(`layers`, `harness-boundary`, `bump-version`, `check`, `release-check`) | 0 | 0 | **0개 크레이트** | `rust-core` |

## 고파급력 주의 구간

아래 기반 크레이트를 수정할 때는 워크스페이스 전반으로 파급되므로 반드시 `cargo check --workspace --all-targets`와 `cargo test --workspace`를 실행해야 합니다.

1. **`lattice-harness-api` (33개 크레이트)** — `ExecContext`, `ActionableError`, `SandboxProfile`, `SandboxIsolation`, `ModelBackend`의 시그니처 변경은 워크스페이스 거의 전체에 영향을 줍니다.
2. **`lattice-sys` (31개 크레이트)** — 메모리 압력(`MemoryPressure`), GPU 워킹셋 한도, OS 하드웨어 프로브 변경이 `lattice-base::resource`를 거쳐 모델 적합성 판정, 엔진 슬롯, BM25 캐시 전체로 전파됩니다.
3. **`lattice-base` (24개 크레이트)** — `SqliteStore`, 테이블 소유권, `MemoryBudgetPlan`, `resource::tasks` 수정은 거의 모든 저장소·메모리·비동기 태스크 동작에 영향을 줍니다.
4. **`lattice-auth` (14개 크레이트)** — 세션 검증, 워크스페이스 RBAC, CSRF, `constant_time_eq` 변경은 모든 HTTP 라우트와 IPC 신뢰 경계에 영향을 줍니다.
5. **`lattice-store-api` (15개 크레이트), `lattice-graph-store` (11개 크레이트)** — 형식화된 변경, 스키마, `GraphWriter` 메서드, `graph_revision()` 변경은 수집·검색·조회·채팅·공간 API 및 `.latticebrain` 백업/복원 호환성에 직결됩니다.
6. **`lattice-egress` (12개 크레이트)** — 외부로 나가는 모든 HTTP 클라이언트와 허용 규칙. 규칙을 느슨하게 바꾸면 기기 밖으로 나가는 길이 열립니다.
7. **`lattice-ipc-proto` (19개 크레이트)** — 와이어 프로토콜 변경 시 `lattice-ipc`, `lattice-backends`, `lattice-engine`, `lattice-sandbox`, `lattice-host` 간 호환성을 함께 검증해야 합니다.

---

## 크레이트별 상세 역할 및 변경 영향도

### L0 계층 — 기반 모듈 및 공용 계약

#### `lattice-harness-api`
- **역할**: 외부 워크스페이스 의존성이 없는 최하위 계약 크레이트. `ExecContext`, `CancelHandle`, `ActionableError`/`ActionCode`, `ModelBackend`, `InferenceEvent`, `SandboxProfile`, `SandboxExecutor`, `SandboxIsolation`, `UiInspector`, `ScreenCapturer`, 메모리 검토 계약, `API_VERSION`을 정의합니다.
- **직접 의존**: 없음.
- **직접 참조자 (24개)**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-base`, `lattice-bench`, `lattice-chat`, `lattice-computer`, `lattice-control-core`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-egress`, `lattice-engine`, `lattice-harness`, `lattice-host`, `lattice-inferd`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-ipc-proto`, `lattice-model-manifest`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-sandbox`.
- **전이 파급 반경 (33개 크레이트)**: 직접 참조자와 `lattice-code-grammar`, `lattice-graph-store`, `lattice-ingest`, `lattice-knowledge`, `lattice-packs`, `lattice-retrieval`, `lattice-search`, `lattice-sync`, `lattice-text`.
- **영향 표면**: 전체 Rust 내부 API, HTTP 오류 JSON 계약(`ActionableError`), 샌드박스 격리 계약, OpenAPI 오류 스키마, 프런트엔드 오류 처리기.
- **수정 시 검증**: `cargo test --workspace`, `cargo xtask layers`.

#### `lattice-sys`
- **역할**: 플랫폼 네이티브 하드웨어 및 OS 텔레메트리(`facts`, `platform`, `bandwidth`, `storage`, `process`, `qos`, `fingerprint`). macOS 통합 메모리 압력, Metal GPU 워킹셋 상한, Windows/Linux RAM·CPU 상태를 측정합니다. Linux에서는 `reach`가 시작한 프로그램을 허용한 연결 안에 묶어 둡니다.
- **직접 의존**: 없음.
- **직접 참조자 (13개)**: `lattice-backends`, `lattice-base`, `lattice-bench`, `lattice-computer`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-egress`, `lattice-harness`, `lattice-host`, `lattice-inferd`, `lattice-platform`, `lattice-vault`.
- **전이 파급 반경 (31개 크레이트)**: 직접 참조자와 `lattice-agent`, `lattice-auth`, `lattice-chat`, `lattice-code-grammar`, `lattice-engine`, `lattice-graph-store`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-knowledge`, `lattice-packs`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`, `lattice-sync`, `lattice-text`.
- **영향 표면**: `/models/fit` 실행 가능성 판정, `POST /models/load` 메모리 부족 거부(`fit.refused.memory_busy`), `/host/diagnostics/export`, 엔진 슬롯 예산.
- **수정 시 검증**: `cargo test -p lattice-sys -p lattice-base -p lattice-backends` 및 `rust-macos`·`rust-windows` CI.

#### `lattice-base`
- **역할**: 공용 런타임 코어. SQLite 저장소 풀·테이블 소유권·체크포인트(`store`), `MemoryBudgetPlan`·압력 단계·KV 예산·전력에 맞춘 작업 배치(`resource`), 이름 기반 비동기 태스크·스레드 등록부(`resource::tasks`), 경로 정규화(`paths`), 민감 정보 마스킹(`redact`), JSON/시간 유틸리티를 제공합니다.
- **직접 의존**: `lattice-harness-api`, `lattice-sys`, `lattice-vault`.
- **직접 참조자 (24개)**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-code-grammar`, `lattice-egress`, `lattice-engine`, `lattice-graph-store`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-knowledge`, `lattice-packs`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`, `lattice-sync`, `lattice-text`.
- **전이 파급 반경 (24개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: 모든 SQLite DB 핸들, 메모리 승인, 백그라운드 작업 시점, `/host/metrics` 태스크 지표.
- **수정 시 검증**: `cargo test -p lattice-base`, `cargo test --workspace`, `cargo xtask harness-boundary`.

#### `lattice-vault`
- **역할**: 암호화한 데이터 폴더의 키(`vault`, `keyring`, `keyfile`), 기기 키를 두는 보관함(`device`), 복구 코드(`recovery`), 데이터베이스가 아닌 파일의 봉인 형식(`sealed`, `files`)을 맡습니다. `files::holds_content`가 가리키는 경로는 모두 `std::fs` 대신 `files::read`와 `files::write`를 씁니다.
- **직접 의존**: `lattice-sys`.
- **직접 참조자 (12개)**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-chat`, `lattice-graph-store`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-platform`, `lattice-sandbox`, `lattice-search`, `lattice-sync`.
- **전이 파급 반경 (25개 크레이트)**: 직접 참조자와 `lattice-backends`, `lattice-bench`, `lattice-code-grammar`, `lattice-egress`, `lattice-engine`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-knowledge`, `lattice-packs`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-text`.
- **영향 표면**: 데이터 폴더에서 내용이 든 모든 파일, `/api/vault/*`, 백업, 작업 공간 완전 삭제. 형식을 바꿔도 전에 만든 폴더와 백업을 읽을 수 있어야 합니다.
- **수정 시 검증**: `cargo test -p lattice-vault -p lattice-base`, `cargo test -p lattice-host --test vault`. 키 보관함은 실제 macOS, Windows, Linux 세션에서 확인해야 합니다.

#### `lattice-text`
- **역할**: 결정적 LLM 출력 파싱(`parse::action::extract_action_details`: think 블록 제거, 코드 펜스 추출, 객체 슬라이싱, 후행 쉼표·Python 리터럴 복구), 프로파일 프로브(`profile`, `probe`), 쓰기 정화(`sanitize`), 비신뢰 문서 경계(`untrusted`), diff 유틸리티(`pydiff`).
- **직접 의존**: `lattice-base`.
- **직접 참조자 (14개)**: `lattice-agent`, `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-graph-store`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`.
- **전이 파급 반경 (18개 크레이트)**: 직접 참조자와 `lattice-packs`, `lattice-platform`, `lattice-rag`, `lattice-sync`.
- **영향 표면**: 단일 에이전트 도구 호출 파싱 및 `LoopTrace` 복구 기록, 백엔드 프로파일 측정, 채팅 출력 정화, 문서 내 삽입 지시 차단.
- **수정 시 검증**: `cargo test -p lattice-text -p lattice-agent -p lattice-backends`.

#### `lattice-store-api`
- **역할**: SQL 없이 그래프 저장소의 계약만 담습니다. 그래프 레코드, 영수증이 나오는 변경 묶음(`mutation::GraphWritePort`), 그래프 에폭과 계보, 추출·수명 주기 타입, 작업 명세, 이전 답변을 다시 주는 규칙(`answers`)이 있습니다.
- **직접 의존**: 없음.
- **직접 참조자 (11개)**: `lattice-chat`, `lattice-graph-store`, `lattice-host`, `lattice-inferd`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-search`.
- **전이 파급 반경 (15개 크레이트)**: 직접 참조자와 `lattice-backends`, `lattice-bench`, `lattice-rag`, `lattice-sync`.
- **영향 표면**: 데이터베이스를 열지 않고 그래프 데이터를 다루는 모든 크레이트.
- **수정 시 검증**: `cargo test -p lattice-store-api -p lattice-graph-store`와 `cargo xtask layers`.

#### `lattice-ipc-proto`
- **역할**: 로컬 역할 IPC 피어, 샌드박스 실행기, 네이티브 엔진 사이드카 간에 공유하는 프레임 메시지 스키마(`engine`)와 파일시스템 유틸리티(`fsutil`).
- **직접 의존**: `lattice-harness-api`.
- **직접 참조자 (9개)**: `lattice-backends`, `lattice-computer`, `lattice-egress`, `lattice-engine`, `lattice-host`, `lattice-inferd`, `lattice-ipc`, `lattice-packs`, `lattice-sandbox`.
- **전이 파급 반경 (19개 크레이트)**: 직접 참조자와 `lattice-agent`, `lattice-bench`, `lattice-chat`, `lattice-ingest`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-search`, `lattice-sync`.
- **영향 표면**: 역할 IPC 소켓/파이프 통신, 네이티브 엔진 사이드카 프로토콜, 키체인 비밀 전송.
- **수정 시 검증**: `cargo test -p lattice-ipc-proto -p lattice-ipc -p lattice-engine -p lattice-backends`.

#### `lattice-code-grammar`
- **역할**: 소스 코드 청킹, 저장소 코드 맵 생성, 샌드박스 문법 검사를 위한 Tree-sitter AST 파서(`ast`).
- **직접 의존**: `lattice-base`.
- **직접 참조자 (5개)**: `lattice-agent`, `lattice-ingest-pipeline`, `lattice-platform-agent`, `lattice-rag`, `lattice-sandbox`.
- **전이 파급 반경 (11개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-packs`, `lattice-retrieval`.
- **영향 표면**: 코드 파일 수집, 저장소 코드 그래프 검색, 에이전트 코드 분석 도구.
- **수정 시 검증**: `cargo test -p lattice-code-grammar -p lattice-ingest-pipeline -p lattice-rag`.

#### `lattice-render`
- **역할**: 외부 런타임 의존성이 없는 순수 Rust 결정적 내보내기 엔진. 16.0.0에 추가된 **3D glTF 2.0 바이너리 인코더(`spatial::glb`)**와 DOCX(`office`), PDF(`pdf`), PPTX(`presentation`), 고정소수점 XLSX(`xlsx`) 생성기를 담당합니다.
- **직접 의존**: 없음 (dev-dep: `lattice-ingest-pipeline`).
- **직접 참조자 (6개)**: `lattice-agent`, `lattice-chat`, `lattice-host`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`.
- **전이 파급 반경 (7개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: `/api/spatial/exports` 네이티브 `.glb` 생성 및 Blender `.blend` 변환용 입력 GLB, 채팅/에이전트 문서 생성, What-If 엑셀 내보내기.
- **수정 시 검증**: `cargo test -p lattice-render -p lattice-host`.

#### `lattice-model-manifest`
- **역할**: 모델을 실행하지 않고 안전하게 바이너리 헤더를 검사하는 `gguf`·`safetensors` 파서. 16.0.0에서 **Muse Glimmer 1.5(`muse-glimmer`)**, **DFlash-2 드래프터(`dflash`)**, **`clip.vision.projector_type`(`mmproj`)** 메타데이터 추출을 지원하며 `rust/fuzz` 퍼징 타깃을 제공합니다.
- **직접 의존**: `lattice-harness-api`.
- **직접 참조자 (1개)**: `lattice-backends`.
- **전이 파급 반경 (3개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-host`.
- **영향 표면**: `POST /models/fit` 메모리·KV 캐시 계산, GGUF/Safetensors 호환성 검증, `rust-fuzz` CI 잡.
- **수정 시 검증**: `cargo test -p lattice-model-manifest -p lattice-backends`.

#### `lattice-plugin-api`
- **역할**: 팩을 실행하는 엔진 없이 애플리케이션이 팩을 다루는 데 필요한 것을 모았습니다. 팩 매니페스트와 전송 형식, 번들 서명과 투명성 검사, 팩 저장소와 레지스트리, `lattice-pluginhostd`를 시작하는 클라이언트가 있습니다. 계약 파일은 `plugins/protocol`의 사본이므로 그쪽을 먼저 고칩니다.
- **직접 의존**: 없음.
- **직접 참조자 (5개)**: `lattice-auth`, `lattice-computer`, `lattice-host`, `lattice-packs`, `lattice-plugin-host`.
- **전이 파급 반경 (17개 크레이트)**: 직접 참조자와 `lattice-agent`, `lattice-bench`, `lattice-chat`, `lattice-harness`, `lattice-ingest`, `lattice-ipc`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`.
- **영향 표면**: 팩 설치, `/api/packs` 라우트, 플러그인 호스트 호출.
- **수정 시 검증**: `cargo test -p lattice-plugin-api -p lattice-plugin-host -p lattice-packs`.

---

### L1 계층 — 보안 정책 및 영구 지식 저장소

#### `lattice-auth`
- **역할**: 인증, 세션 쿠키, 설치 토큰, CSRF 검증, 엔터프라이즈 RBAC, 상수 시간 비교(`enterprise::constant_time_eq`), SQLite 감사 로그(`audit_sqlite`), HTTP 오류 응답 규격, 변경 제안 거버넌스 기반.
- **직접 의존**: `lattice-base`, `lattice-harness-api`, `lattice-plugin-api`, `lattice-vault`.
- **직접 참조자 (11개)**: `lattice-agent`, `lattice-chat`, `lattice-harness`, `lattice-host`, `lattice-ingest`, `lattice-ipc`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`.
- **전이 파급 반경 (14개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-packs`, `lattice-rag`.
- **영향 표면**: 모든 인증 HTTP 라우트, `/api/spatial/*` 소유자 및 승인 토큰 검증, 검토 센터 승인 흐름, 감사 로그, Docker 인증 스모크 테스트.
- **수정 시 검증**: `cargo test -p lattice-auth -p lattice-platform -p lattice-host`.

#### `lattice-egress`
- **역할**: 모든 HTTP 클라이언트를 용도가 적힌 `HttpClientSpec`으로 만들고, 요청과 리다이렉트마다 연결 전에 그 용도의 규칙으로 판정합니다. 워커 클라이언트, LLM HTTP 클라이언트, 임베딩·재랭킹 클라이언트도 여기 있습니다.
- **직접 의존**: `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-sys`.
- **직접 참조자 (12개)**: `lattice-agent`, `lattice-backends`, `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-search`, `lattice-sync`.
- **전이 파급 반경 (12개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: 모델 제공자, MCP 서버, 카탈로그, 웹훅, Python 워커, 로컬 모델 서버. 제공자·MCP·워커는 인터넷 주소로 가는 평문 HTTP를 거부합니다.
- **수정 시 검증**: `cargo test -p lattice-egress -p lattice-backends -p lattice-chat`와 `cargo xtask harness-boundary`.

#### `lattice-knowledge`
- **역할**: 저장을 뺀 그래프의 의미를 맡습니다. 개념·관계 추출, 소유자 전용 버전 업무 명세와 정확한 십진수 검사, 결정과 실제 결과의 비교, 가정 분석, 아카이브 한도와 패키지 교체를 담당합니다. 읽기와 쓰기는 `lattice-graph-store`를 거칩니다.
- **직접 의존**: `lattice-base`, `lattice-store-api`, `lattice-text` (dev-dep: `lattice-egress`).
- **직접 참조자 (9개)**: `lattice-backends`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-platform`, `lattice-platform-agent`, `lattice-retrieval`, `lattice-search`.
- **전이 파급 반경 (11개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-rag`.
- **영향 표면**: 수집 중 추출, `/api/brain/task-specs/*`, `/api/brain/decisions/*`, `/api/brain/calibration`, `/api/brain/whatif/*`, 아카이브 가져오기 한도.
- **수정 시 검증**: `cargo test -p lattice-knowledge -p lattice-platform -p lattice-retrieval -p lattice-host` (이식성 아카이브 복원 테스트 필수 확인).

#### `lattice-graph-store`
- **역할**: 그래프 SQL의 유일한 소유자입니다. 단일 라이터 `GraphWriter`, 검증한 사본을 먼저 만드는 스키마 업그레이드, 커밋 로그와 계보, 워크스페이스·열람자 범위 읽기, 이원 시간 이력, 한국어 용어 인덱스, 무결성 검사와 복구, 재사용 답변과 프롬프트 부분별로 들어간 기록을 담는 별도 `cag.sqlite`를 맡습니다.
- **직접 의존**: `lattice-base`, `lattice-store-api`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-knowledge`).
- **직접 참조자 (11개)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-platform`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`, `lattice-search`, `lattice-sync`.
- **전이 파급 반경 (11개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: 실제 Brain 데이터베이스, `.latticebrain` 아카이브, `ltcai doctor`, 모든 검색·조회·수집 경로.
- **수정 시 검증**: `cargo test -p lattice-graph-store -p lattice-platform -p lattice-platform-agent -p lattice-host`와 `cargo xtask storage-boundaries`.

#### `lattice-control-core`
- **역할**: 데스크톱 제어 루프의 순수 로직입니다. 사람이 한 번 승인하는 작업 리스, 실시간 에폭과 다시 비교하는 일회용 허가, 프레임 차이, 입력 소유권, 동의와 긴급 중단 상태, 제어 프로세스의 메시지를 담습니다.
- **직접 의존**: `lattice-harness-api`.
- **직접 참조자 (7개)**: `lattice-agent`, `lattice-computer`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-harness`, `lattice-host`.
- **전이 파급 반경 (10개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-chat`, `lattice-platform-agent`.
- **영향 표면**: 컴퓨터 사용 승인, 분리된 제어 프로세스와 그 안전 보장.
- **수정 시 검증**: `cargo test -p lattice-control-core -p lattice-computer`와 `cargo xtask layers`(클로저 규칙).

---

### L2 계층 — 핵심 엔진, 런타임 및 기능 구현

#### `lattice-search`
- **역할**: 모든 로컬 검색·그래프 지능 엔진. BM25F 키워드 검색(`bm25`), 네이티브 HNSW 벡터 인덱스, 하이브리드 RRF, 이원 시간 순위, 주장 단위 근거 검증(`grounding`), Global GraphRAG 커뮤니티(`communities`), **결정적 3D 공간 레이아웃(`graph_layout`, `LAYOUT_VERSION`, `compute_snapshot_id`, `SpatialScene`, `community_hulls`/`community_index`)**, 문맥 예산 조립, RAG 평가 스위트.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-knowledge`, `lattice-store-api`, `lattice-text`, `lattice-vault`.
- **직접 참조자 (6개)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-platform-agent`, `lattice-rag`, `lattice-retrieval`.
- **전이 파급 반경 (6개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: `/search`, `/knowledge-graph/graph?dim=3d&layout=precomputed`, 3D 탐색기·북마크·내보내기·채팅 `retrieval_edges` 전반의 `snapshot_id` 일관성, 근거 배지, RAG 회귀 게이트.
- **수정 시 검증**: `cargo test -p lattice-search -p lattice-retrieval -p lattice-chat -p lattice-host`.

#### `lattice-ipc`
- **역할**: 로컬 역할 전송 계층(Unix 도메인 소켓 피어 자격 증명 검증, Windows 프로세스 내부 프레임 채널), OS 키체인 비밀 저장소(`keychain`, `secrets`) 및 `0600` 원자적 폴백, 승인·감사 브리지, 마이그레이션 헬퍼.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`.
- **직접 참조자 (3개)**: `lattice-chat`, `lattice-host`, `lattice-platform`.
- **전이 파급 반경 (5개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-platform-agent`.
- **영향 표면**: 클라우드 API 키 저장(`POST/DELETE /api/cloud/config`), 역할 격리 채널, 호스트-워커 비밀 분리.
- **수정 시 검증**: `cargo test -p lattice-ipc -p lattice-platform -p lattice-host` (`rust-macos`, `rust-windows`).

#### `lattice-agent`
- **역할**: 단일 에이전트 실행 루프, `LoopTrace` 관측, Fail-Closed 검증기(`NEEDS_REVIEW`), `DurableWorkflowStore` 원자적 체크포인트 및 SHA-256 `idempotency_ledger`, `lattice.workflow.handoff.v1` 무결성 검증, 프롬프트 프로필(`standard`/`compact`/`guided`), 네이티브 도구. 상세 구조는 [lattice-agent 구조](crates/lattice-agent-ARCHITECTURE.md) 참고.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-control-core`, `lattice-egress`, `lattice-harness-api`, `lattice-render`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-harness`).
- **직접 참조자 (4개)**: `lattice-bench`, `lattice-chat`, `lattice-host`, `lattice-platform-agent`.
- **전이 파급 반경 (4개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: 에이전트 실행, 내구 워크플로우 체크포인트·승인, 검토 센터, MCP 도구, `/agent/*` API.
- **수정 시 검증**: `cargo test -p lattice-agent -p lattice-platform-agent -p lattice-host`.

#### `lattice-desktop-macos`
- **역할**: 제어 프로세스가 쓰는 macOS 연결부입니다. ScreenCaptureKit 캡처, 접근성 트리, 입력 전달, 이벤트 탭, 화면 HUD, 권한 확인, 프로세스 샌드박스가 있습니다. 다른 시스템에서는 빈 크레이트입니다.
- **직접 의존**: `lattice-control-core`, `lattice-harness-api`, `lattice-sys`.
- **직접 참조자 (1개)**: `lattice-computer`.
- **전이 파급 반경 (3개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-host`.
- **영향 표면**: macOS의 컴퓨터 사용 기능. 기기 동작은 실제 Mac에서 확인해야 합니다.
- **수정 시 검증**: macOS에서 `cargo test -p lattice-desktop-macos -p lattice-computer`(`rust-macos`).

#### `lattice-desktop-windows`
- **역할**: 제어 프로세스가 쓰는 Windows 연결부입니다. 접근성, 화면 캡처, 입력이 있습니다. 좌표, 키, 역할, 경로, 신뢰 판단은 모든 시스템에서 빌드하고 테스트합니다.
- **직접 의존**: `lattice-control-core`, `lattice-harness-api`, `lattice-sys`.
- **직접 참조자 (1개)**: `lattice-computer`.
- **전이 파급 반경 (3개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-host`.
- **영향 표면**: Windows 컴퓨터 사용 기능. 기기 동작은 실제 Windows 컴퓨터에서 확인해야 합니다.
- **수정 시 검증**: `cargo test -p lattice-desktop-windows -p lattice-control-core`.

#### `lattice-desktop-linux`
- **역할**: 제어 프로세스가 쓰는 Linux 연결부입니다. 접근성, 화면 캡처, 입력이 있습니다. 기능 확인, 좌표, 키, 배치, 픽셀 처리는 모든 시스템에서 빌드하고 테스트합니다.
- **직접 의존**: `lattice-control-core`, `lattice-harness-api`, `lattice-sys`.
- **직접 참조자 (1개)**: `lattice-computer`.
- **전이 파급 반경 (3개 크레이트)**: 직접 참조자와 `lattice-bench`, `lattice-host`.
- **영향 표면**: Linux 컴퓨터 사용 기능. 기기 동작은 실제 Linux 데스크톱에서 확인해야 합니다.
- **수정 시 검증**: `cargo test -p lattice-desktop-linux -p lattice-control-core`.

#### `lattice-ingest-pipeline`
- **역할**: 최대 4,000,000자 순수 Rust 문서 파싱(`.hwpx`, `.hwp` 5.0 OLE2/CFB, PDF, DOCX, PPTX, XLSX, Markdown, 소스 코드), 페이지·표·OCR 출처를 보존하는 구조 기반 청킹, SHA-256 미변경 청크 재사용(`incremental_sync`), 폴더 감시 증분 동기화(`incremental_watch`).
- **직접 의존**: `lattice-base`, `lattice-code-grammar`, `lattice-graph-store`, `lattice-harness-api`, `lattice-knowledge`, `lattice-store-api`, `lattice-text`.
- **직접 참조자 (4개)**: `lattice-host`, `lattice-ingest`, `lattice-platform-agent`, `lattice-retrieval`.
- **전이 파급 반경 (5개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 문서 가져오기 품질, 청크 출처 메타데이터, 폴더 감시 동기화, `.hwpx`/`.hwp`/PDF 파싱 정확도.
- **수정 시 검증**: `cargo test -p lattice-ingest-pipeline -p lattice-ingest`.

#### `lattice-backends`
- **역할**: 모델 카탈로그(**Muse Glimmer 1.5 30B Apache 2.0** 포함), 고정 리비전 HF GGUF 번들 선택(`hf_gguf`: primary + `dflash` + `mmproj` + `lora`), **`SpeculativeChoice::DFlash2`와 `CompanionBudget`를 지원하는 `fit_planner`**, **`POST /models/fit` 처리기(`fit_api`)**, **고정 빌드 `llama-server` 수명 주기(`data/llama_server_pin.json`), 비정상 종료 뒤 재시작, 소유자별 프롬프트 슬롯와 `MmprojCompatCache` 1회 텍스트 폴백(`servers/llama.rs`, `llama_mmproj.rs`)**, Ollama·oMLX·Anthropic·OpenAI 호환·MLX 브리지 어댑터, SHA-256 다운로드 검증.
- **직접 의존**: `lattice-base`, `lattice-egress`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-knowledge`, `lattice-model-manifest`, `lattice-sys`, `lattice-text` (dev-dep: `lattice-harness`).
- **직접 참조자 (2개)**: `lattice-bench`, `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: `/models/fit`, `/models/load`, `/models/unload`, `/models/recommendations`, `/agent/llm`, 웹 스튜디오 모델/라이브러리(`MuseGlimmerShowcase`, `ModelFitIndicator`, `SpeculativeStatus`), OpenAPI `models_fit.json`.
- **수정 시 검증**: `cargo test -p lattice-backends -p lattice-host`, `npm run frontend:openapi:check`.

#### `lattice-harness`
- **역할**: 정책 제어 오케스트레이션 평면. `InferenceGateway`(입장 제어, 안정적 프롬프트 접두사, 샘플링, `OutputGuard` 반복 루프 차단, `InferenceEvent` 링 버퍼), `GatewayFactory`, `GovernedSandbox` 강제 래퍼, `memory_reviews` 스테이징·승인과 오래 남는 거절, 되풀이된 실행·메모에서 만든 제안, 컨텍스트 압축, 서킷 브레이커, 평가 게이트를 소유합니다.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-control-core`, `lattice-harness-api`, `lattice-sys`, `lattice-text`, `lattice-vault`.
- **직접 참조자 (2개)**: `lattice-bench`, `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: 관문을 거치는 모든 LLM 호출(`/chat`, `/agent/llm`, `/worker/llm/stream`), 모든 샌드박스 실행(Blender 5.3.1 `.blend` 내보내기 포함), 하네스 메모리 사이드카 DB, `/host/metrics`.
- **수정 시 검증**: `cargo test -p lattice-harness -p lattice-host`, `cargo xtask harness-boundary`.

#### `lattice-sandbox`
- **역할**: `SandboxExecutor`의 OS별 강제 격리 구현. macOS Seatbelt(`seatbelt.rs`, `exec_unix.rs`), Linux bubblewrap + seccomp-bpf(`linux_bwrap.rs`, `seccomp.rs`), Windows Job Object + 실행별 AppContainer(`windows_job.rs`, `windows_appcontainer.rs`), `rlimit` 자원 상한, 출력 스풀링, 스냅샷·패치 롤백.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-harness`).
- **직접 참조자 (2개)**: `lattice-host`, `lattice-packs`.
- **전이 파급 반경 (3개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 코드 실행 도구, **Blender 5.3.1 `.blend` 내보내기 샌드박스**, [코드 샌드박스 규칙](SANDBOX.md) 보안 보증.
- **수정 시 검증**: `cargo test -p lattice-sandbox -p lattice-host` (macOS·Linux·Windows CI 전체 통과 필수).

#### `lattice-engine`
- **역할**: 독립 네이티브 추론 엔진 사이드카 바이너리, FFI 백엔드 래퍼(`ffi_backend`), 시퀀스 상태(`sequence`), 문법 제약 샘플러(`grammar`, `sampler`), MoE 전문가 캐시(`expert_cache`).
- **직접 의존**: `lattice-base`, `lattice-harness-api`, `lattice-ipc-proto`.
- **직접 참조자 (0개)**: 없음.
- **전이 파급 반경 (0개 크레이트)**: 없음.
- **영향 표면**: 네이티브 엔진 사이드카 실행 및 바이너리 빌드.
- **수정 시 검증**: `cargo test -p lattice-engine`.

#### `lattice-plugin-host`
- **역할**: 표준 입출력으로 WASM 팩을 실행하는 별도 `lattice-pluginhostd` 프로세스입니다. 컴포넌트는 `plugin.wit`가 제공하는 것만 호출할 수 있고, 호출마다 애플리케이션이 허용 여부를 정합니다. `bridge`는 `plugins/tools/pack/src/bridge.rs`의 사본이므로 그쪽을 먼저 고칩니다.
- **직접 의존**: `lattice-plugin-api`.
- **직접 참조자 (0개)**: 없음.
- **전이 파급 반경 (0개 크레이트)**: 없음.
- **영향 표면**: 설치된 WASM 팩 실행. `lattice-packs`가 팩을 실행할 때 시작하고 쉬면 끝냅니다.
- **수정 시 검증**: `cargo test -p lattice-plugin-api -p lattice-plugin-host`, `node scripts/smoke_packs.mjs`.

#### `lattice-inferd`
- **역할**: 이 컴퓨터에서 처리하는 음성 기능입니다. 음성 감지, 사람이 말하면 재생을 멈추는 끼어들기, 인식, 합성, 회의 기록과 여기에 쓰는 모델이 있습니다. 네트워크 연결은 열지 않습니다.
- **직접 의존**: `lattice-harness-api`, `lattice-ipc-proto`, `lattice-store-api`, `lattice-sys` (dev-dep: `lattice-control-core`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: `/api/speech/*`, 음성 대화와 회의록 화면. 애플리케이션은 이 크레이트를 샌드박스 안의 별도 `lattice-inferd` 프로그램으로 실행합니다.
- **수정 시 검증**: `cargo test -p lattice-inferd`.

#### `lattice-sync`
- **역할**: 본인의 기기끼리 워크스페이스를 동기화합니다. 여섯 자리 숫자 비교 페어링, 상호 인증 QUIC, 암호화 봉투, 인과 순서로 합치는 편집 복제본과 원장(`device_sync.sqlite`), 오프라인 교환 파일, 워크플로 실행 이전, 중계 서버 접속, 신뢰한 기기에 맡기는 색인 계산을 맡습니다. 그래프는 `Projection`을 통해 호스트가 읽고 씁니다.
- **직접 의존**: `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-vault`.
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: `/api/devices` 경로 22개, 설정의 내 기기 화면, 그래프의 공유 항목. 기본으로 꺼져 있습니다.
- **수정 시 검증**: `cargo test -p lattice-sync`, `cargo test -p lattice-host --test paired_devices --test paired_binaries`.

---

### L3 계층 — 도메인 서비스 및 HTTP 표면

#### `lattice-platform`
- **역할**: 에이전트에 의존하지 않는 워크스페이스·조직·관리·멤버십 라우트, 네트워크 경계 및 클라우드 외부 전송 정책(`network_boundary`), 암호화 `.latticebrain` 백업/복원 및 SQLite 객체 허용 목록(`portability`), 검토 큐 저장소(`review_queue`), 모델 운영 메타데이터, **웹 스튜디오 정적 자산 HTTP 서버(`shell/static_ui/http.rs`: `.glb` -> `model/gltf-binary`, `.gltf` -> `model/gltf+json`)**. 상세 구조는 [lattice-platform 구조](crates/lattice-platform-ARCHITECTURE.md) 참고.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-ipc`, `lattice-knowledge`, `lattice-render`, `lattice-store-api`, `lattice-sys`, `lattice-vault`.
- **직접 참조자 (2개)**: `lattice-host`, `lattice-platform-agent`.
- **전이 파급 반경 (3개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 관리자·설정 UI, `.latticebrain` 내보내기/복원 및 롤백 안전성, Three.js `.glb` 정적 자산 서빙, 네트워크 보안 상태.
- **수정 시 검증**: `cargo test -p lattice-platform -p lattice-platform-agent -p lattice-host`.

#### `lattice-chat`
- **역할**: 대화 이력 저장(`history`), 근거 기반 RAG 채팅 오케스트레이션(`pipeline`), 클라우드 비밀 파일 유출 차단 경계(`boundary`, `cloud`), **공간 검색 추적 스트리밍(`pipeline/spatial.rs`: `spatial_snapshot_id` 전달 시 `event: retrieval_edges` SSE 송출)**, 의도 분기, 채팅 내 문서 생성.
- **직접 의존**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-ipc`, `lattice-knowledge`, `lattice-render`, `lattice-search`, `lattice-store-api`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-harness`).
- **직접 참조자 (2개)**: `lattice-bench`, `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: `POST /chat` SSE 계약(`chat.json` OpenAPI), 웹 스튜디오 브레인 채팅 + 3D 지식 탐색기 실시간 검색 빔 시각화, 대화 격리.
- **수정 시 검증**: `cargo test -p lattice-chat -p lattice-host`, `npm run frontend:openapi:check`.

#### `lattice-computer`
- **역할**: 별도 제어 프로세스로 화면을 보고 입력합니다. 캡처와 PNG 출력, 형식화된 제어 요청, 권한 진단을 맡고, 다른 시스템에서는 지원하지 않는다고 명시합니다. 판단 로직은 `lattice-control-core`에, 플랫폼 바인딩은 `lattice-desktop-*` 크레이트에 있습니다.
- **직접 의존**: `lattice-control-core`, `lattice-desktop-linux`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-harness-api`, `lattice-ipc-proto`, `lattice-plugin-api`, `lattice-sys` (dev-dep: `lattice-auth`, `lattice-harness`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 데스크톱 컴퓨터 제어 도구, macOS 화면 기록·손쉬운 사용 권한 안내, 긴급 중단 안전 보장.
- **수정 시 검증**: `cargo test -p lattice-computer` (`rust-macos`, `rust-windows` CI).

#### `lattice-ingest`
- **역할**: 파일 업로드(`api`), 로컬 폴더 등록·감시 승인(`local_files_api`), 브라우저 확장 캡처(`browser_api`) 인증 HTTP 라우트 및 백그라운드 임베딩·인덱싱 작업 큐(`jobs`, `worker`).
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-store-api`, `lattice-text`, `lattice-vault` (dev-dep: `lattice-code-grammar`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 웹 스튜디오 캡처 화면, 브라우저 확장 캡처 API, 백그라운드 임베딩 큐, 감시 폴더 승인 보안.
- **수정 시 검증**: `cargo test -p lattice-ingest -p lattice-host`.

#### `lattice-rag`
- **역할**: 로컬 ONNX Runtime 모델 실행(`onnx`, `text_models`, `embed`, `rerank`, `image_index`), 공유 벡터 공간 이미지·텍스트 검색 채널(`channels`), 코드 그래프 인덱싱(`code_graph`, `repo_map`), 하이브리드 RRF 점수화(`hybrid`, `rrf`). ML 검색 스택을 Python 워커에서 완전히 분리 유지합니다.
- **직접 의존**: `lattice-base`, `lattice-code-grammar`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-search` (dev-dep: `lattice-store-api`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 시맨틱 벡터 검색, 크로스 인코더 재랭킹, 이미지 검색 레인, 저장소 코드 그래프 검색, ONNX `EmbeddedSlot` 수명 주기.
- **수정 시 검증**: `cargo test -p lattice-rag -p lattice-host`.

#### `lattice-retrieval`
- **역할**: `lattice-search`와 `lattice-knowledge` 위의 HTTP API 계층. `/knowledge-graph/graph`(**3D `snapshot_id`, `layout_version`, `graph_revision`, `truncated`, `community_index`, `superseded`**), 브레인·업무 명세(`/api/brain/*`), 기억, 크로니클, 가든, 컬렉션, 커맨드 센터, 근거, 검색 라우트를 제공합니다.
- **직접 의존**: `lattice-auth`, `lattice-base`, `lattice-egress`, `lattice-graph-store`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-render`, `lattice-search`, `lattice-store-api`, `lattice-text`.
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 웹 스튜디오 브레인, 3D 탐색기, 기억, 크로니클, 업무 가르치기 스튜디오, What-If 패널, 검색 UI, OpenAPI `knowledge_search.json`.
- **수정 시 검증**: `cargo test -p lattice-retrieval -p lattice-host`, `npm run frontend:openapi:check`.

#### `lattice-packs`
- **역할**: 애플리케이션이 팩을 쓰는 방식을 담당합니다. 신뢰하는 키, 정확한 권한에 대한 동의, 설치와 이전 버전 복귀, 샌드박스 안의 네이티브 프로세스, 플러그인 호스트, 실행, 승인, 암호화한 기록이 있습니다. 그래프, 모델, 네트워크는 알지 못합니다. 이런 호출은 `lattice-host`가 `services::Services`로 호출자 한 명씩 처리합니다.
- **직접 의존**: `lattice-base`, `lattice-ipc-proto`, `lattice-plugin-api`, `lattice-sandbox`.
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: `/api/packs` 라우트, 라이브러리의 팩 목록, `plugins/`의 모든 팩.
- **수정 시 검증**: `cargo test -p lattice-packs -p lattice-host`, 이어서 `node scripts/build_native.mjs host`와 `node scripts/smoke_packs.mjs`.

---

### L4 계층 — 애플리케이션 호스트 및 에이전트 거버넌스

#### `lattice-platform-agent`
- **역할**: 에이전트 의존 거버넌스 라우트, 워크스페이스 자동화 트리거, 도구 표면 디스크립터 및 허용 목록 투영(`toolsurface`), MCP 서버 엔드포인트, 변경 제안 검토 통합. 상세 구조는 [lattice-platform-agent 구조](crates/lattice-platform-agent-ARCHITECTURE.md) 참고.
- **직접 의존**: `lattice-agent`, `lattice-auth`, `lattice-base`, `lattice-code-grammar`, `lattice-egress`, `lattice-graph-store`, `lattice-harness-api`, `lattice-ingest-pipeline`, `lattice-knowledge`, `lattice-platform`, `lattice-render`, `lattice-search`, `lattice-store-api`, `lattice-text` (dev-dep: `lattice-harness`, `lattice-sandbox`).
- **직접 참조자 (1개)**: `lattice-host`.
- **전이 파급 반경 (2개 크레이트)**: 직접 참조자와 `lattice-bench`.
- **영향 표면**: 작업/실행/검토 화면, MCP 도구 카탈로그, 검토 센터 승인, 워크플로우 자동화 스케줄, `models_catalog_replay` 패리티 테스트.
- **수정 시 검증**: `cargo test -p lattice-platform-agent -p lattice-host`.

#### `lattice-host`
- **역할**: 최상위 실행 바이너리(`lattice-host`), CLI(`cli`), 봉인 `HarnessRouter` HTTP 게이트웨이(`gateway`, `exec_layer`), **Spatial Studio API(`gateway/spatial/{mod,exports,blender,export_graph.py}`: 12개 `/api/spatial/*` 라우트, 네이티브 GLB P0 + Blender 5.3.1 강제 샌드박스 TOFU 브리지 P1)**, **`POST /models/fit` 마운트(`worker_gateway/runtime_api.rs`)**, 선택적 Python MLX 워커 슈퍼바이저(`supervisor`), `/host/metrics`, `/host/diagnostics/export`, E2E 통합 테스트 스위트.
- **직접 의존**: `lattice-agent`, `lattice-auth`, `lattice-backends`, `lattice-base`, `lattice-chat`, `lattice-computer`, `lattice-control-core`, `lattice-egress`, `lattice-graph-store`, `lattice-harness`, `lattice-harness-api`, `lattice-inferd`, `lattice-ingest`, `lattice-ingest-pipeline`, `lattice-ipc`, `lattice-ipc-proto`, `lattice-knowledge`, `lattice-packs`, `lattice-platform`, `lattice-platform-agent`, `lattice-plugin-api`, `lattice-rag`, `lattice-render`, `lattice-retrieval`, `lattice-sandbox`, `lattice-search`, `lattice-store-api`, `lattice-sync`, `lattice-sys`, `lattice-text`, `lattice-vault`.
- **직접 참조자 (1개)**: `lattice-bench`.
- **전이 파급 반경 (1개 크레이트)**: 직접 참조자와 같습니다.
- **영향 표면**: 전체 HTTP API 표면, CLI, 데스크톱 호스트 구동, Docker 컨테이너 이미지(`docker-smoke`), OpenAPI 조각(`spatial.json`, `models_fit.json` 등).
- **수정 시 검증**: `cargo test -p lattice-host`, `cargo xtask harness-boundary`, `npm run frontend:openapi:check`, `npm run desktop:tauri:check`.

---

### Dev 계층 — 벤치마크 및 아키텍처 가드레일

#### `lattice-bench`
- **역할**: 전체 스택을 대상으로 한 결정적 성능 벤치마크, 지연 시간 예산 및 검색 품질 회귀 측정 스위트.
- **직접 의존**: `lattice-agent`, `lattice-backends`, `lattice-base`, `lattice-chat`, `lattice-egress`, `lattice-graph-store`, `lattice-harness`, `lattice-harness-api`, `lattice-host`, `lattice-search`, `lattice-sys`, `lattice-text` (dev-dep: `lattice-auth`, `lattice-ingest-pipeline`).
- **직접 참조자 (0개)**: 없음.
- **전이 파급 반경 (0개 크레이트)**: 없음.
- **수정 시 검증**: `cargo test -p lattice-bench`.

#### `lattice-xtask`
- **역할**: `cargo xtask <하위명령>`으로 실행하는 저장소 거버넌스 CLI.
  - `layers` — `layers.json` 계층 방향과 크레이트 간 `pub use lattice_*` 재내보내기 금지 검증.
  - `harness-boundary` — 런타임·샌드박스·HTTP·태스크·계약 크기를 다루는 규칙 9개 검증.
  - `bump-version` / `bump-version --check` — 모든 JSON, TOML, Python, Tauri, 확장 매니페스트의 버전 일관성 동기화.
  - `check` / `release-check` — 정적 게이트, `cargo fmt`, `cargo clippy -- -D warnings` 일괄 실행.
  - `move-proof` — 크레이트 간 안전한 코드 이동 검증.
- **직접 의존**: 없음.
- **직접 참조자 (0개)**: 없음.
- **전이 파급 반경 (0개 크레이트)**: 없음.
- **수정 시 검증**: `cargo test -p lattice-xtask && cargo xtask layers && cargo xtask harness-boundary && cargo xtask bump-version --check`.

---

## 16.2.0 기능별 수정 영향도 빠른 조회표

특정 기능을 변경할 때 함께 점검해야 하는 Rust 크레이트, 계약 파일, 프런트엔드/클라이언트 표면입니다.

| 기능 / 하위 시스템 | 담당 Rust 크레이트 | 계약 / 스키마 파일 | 프런트엔드 / 클라이언트 표면 |
| --- | --- | --- | --- |
| **로컬 모델 허브, 자동 탐색 및 다중 모델 상주** | `lattice-model-manifest` (`gguf`), `lattice-base` (`sandbox_cmd`), `lattice-sandbox` (`seatbelt`, `linux_bwrap`), `lattice-backends` (`runtime/{discovery,discovery_scan,local_hub,registry,load,mod}`), `lattice-host` (`worker_gateway/runtime_api`, `supervisor/worker_env`) | `local_model_discovery.json`, `latticeai/worker_app.py`, `docs/ko/MODEL_POLICY.md` | `frontend/src/api/localModels.ts`, `LocalModelsSection.tsx`, `useLocalModels.ts`, `libraryDomain.ts` |
| **옵트인 Anthropic Resumable Messages Beta (`resumption-2026-10-08`)** | `lattice-backends` (`anthropic_resumption`, `anthropic`) | `docs/ko/MODEL_POLICY.md`, `docs/ko/TRUST_MODEL.md` | 옵트인 클라우드 백엔드 API (`ResumptionConfig`) |
| **3D 지식 탐색기 및 공간 자산** | `lattice-search` (`graph_layout`), `lattice-retrieval` (`knowledge_graph_api`), `lattice-platform` (`static_ui` `.glb` MIME) | `rust/fixtures/openapi/knowledge_search.json`, `scripts/blender/asset_budget.json` | `frontend/src/features/brain3d/`, `frontend/src/assets/spatial/*.glb` |
| **공간 북마크 및 네이티브 GLB / Blender 5.3.1 내보내기** | `lattice-graph-store` (`spatial_schema`, `spatial`), `lattice-render` (`spatial::glb`), `lattice-sandbox` + `lattice-harness`, `lattice-host` (`gateway/spatial`) | `rust/fixtures/openapi/spatial.json` | `frontend/src/api/spatial.ts`, `BlenderExportStudio.tsx`, `SpatialBookmarksBar.tsx`, `SpatialSettingsPanel.tsx` |
| **실시간 채팅 검색 빔 (`event: retrieval_edges`)** | `lattice-chat` (`pipeline/spatial.rs`), `lattice-search` | `rust/fixtures/openapi/chat.json` | `frontend/src/features/brain3d/`, 브레인 채팅 & 3D 탐색기 |
| **Muse Glimmer 1.5 (30B), DFlash-2, `mmproj` 가드 및 `/models/fit`** | `lattice-model-manifest` (`gguf`), `lattice-sys`, `lattice-backends` (`catalog`, `hf_gguf`, `fit_planner`, `fit_api`, `servers/llama*`), `lattice-host` (`runtime_api`) | `rust/fixtures/openapi/models_fit.json`, `rust/lattice-backends/data/model_catalog.json` | `frontend/src/api/modelsFit.ts`, `MuseGlimmerShowcase.tsx`, `ModelFitIndicator.tsx`, `SpeculativeStatus.tsx` |
| **지식 그래프, 이원 시간 이력 및 `.latticebrain` 백업** | `lattice-graph-store`, `lattice-store-api`, `lattice-knowledge`, `lattice-platform` (`portability`), `lattice-ingest-pipeline`, `lattice-ingest` | `docs/ko/kg-schema.md` | 캡처, 기억, 크로니클, 설정 백업/복원 |
| **에이전트 루프, 내구 워크플로우 및 검토 센터** | `lattice-text`, `lattice-agent`, `lattice-harness`, `lattice-platform-agent`, `lattice-auth` | `docs/ko/crates/lattice-agent-ARCHITECTURE.md` | 작업/실행/검토 화면, MCP 서버, CLI |
| **데이터 잠금, 복구 코드, 보안 키** | `lattice-vault`, `lattice-base` (`store`), `lattice-host` (`/api/vault/*`) | `docs/ko/OPERATIONS.md` | 설정 |
| **팩** | `lattice-plugin-api`, `lattice-plugin-host`, `lattice-packs`, `lattice-host` (`/api/packs`) | `plugins/protocol`, `plugins/PACKS.md` | 라이브러리의 팩 목록 |
| **내 기기** | `lattice-sync`, `lattice-egress`, `lattice-host` (`gateway/devices`) | `/api/devices` | 설정의 내 기기 |
| **음성 대화와 회의 기록** | `lattice-inferd`, `lattice-host` (`/api/speech/*`) | `rust/lattice-inferd/src/models.rs` | 음성 화면, 회의 기록 |
| **데스크톱 조작** | `lattice-control-core`, `lattice-computer`, `lattice-desktop-macos`, `lattice-desktop-windows`, `lattice-desktop-linux` | `rust/formal/` | 승인, 사용 표시등, 긴급 중단 |
| **데스크톱 앱, VS Code 및 브라우저 확장** | `lattice-host`, `src-tauri` (독립 워크스페이스), `lattice-ingest` (`browser_api`) | `src-tauri/tauri.conf.json`, `vscode-extension/package.json`, `browser-extension/manifest.json` | 데스크톱 DMG/NSIS/MSI, VS Code VSIX, Chrome/Edge 확장 |

## 관련 문서

- [아키텍처 개요](ARCHITECTURE.md)
- [첫 30분 개발자 안내서](MINIMAL_MENTAL_MODEL.md)
- [16.0.0 Spatial Intelligence Studio 아키텍처 및 실행 계획](V16_0_0_PLAN.md)
- [개발 가이드](DEVELOPMENT.md)
- [코드 샌드박스 규칙](SANDBOX.md)
- [CI 및 릴리스 게이트](CI_AND_RELEASE_GATES.md)
