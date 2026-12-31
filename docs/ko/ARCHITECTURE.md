[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](ARCHITECTURE.md)

# Lattice AI 아키텍처

현재 릴리스: **16.2.0 — Trusted Local Workspace**.

Lattice AI는 로컬 Rust 서버인 `lattice-host`에서 실행됩니다. 호스트는 Three.js PBR 3D 지식 탐색기와 Blender 제작 `.glb` 공간 자산을 포함한 웹 스튜디오를 제공하고 데스크톱 앱, CLI, 확장 프로그램의 요청을 처리합니다. SQLite에 지식 그래프, 공간 북마크·내보내기 원장, 출처 정보, 대화 상태를 저장합니다. 호스트는 로컬 `llama.cpp` 추론을 네이티브로 실행하며 선택적 Apple Silicon MLX 연산에 한해 루프백 Python 워커를 시작합니다.

각 크레이트의 계층, 소유 책임, 직접/전이 변경 영향 반경(Blast Radius) 및 검증 명령은 [**41개 크레이트 역할 및 변경 영향도 가이드**](CRATE_MAP.md)를 참고하세요.

## 16.2.0 구현 경계

Lattice AI 16.2.0은 유지보수 부담이 적은 로컬 모델 런타임 경험에 집중합니다. 읽기 전용 로컬 모델 자동 탐색(`rust/lattice-backends/src/runtime/discovery.rs`, `discovery_scan.rs`), 메모리 예산 기반 다중 모델 상주·LRU 자동 축출·`TransitionGate` 로드/언로드 직렬화(`local_hub.rs`, `registry.rs`), 로컬 모델 허브 UI(`frontend/src/features/library/LocalModelsSection.tsx`), `latticeai/worker_app.py`·`sandbox_cmd.rs`·`seatbelt.rs`·`linux_bwrap.rs`의 정규화 읽기 전용 외부 모델 루트 허용 목록, 그리고 장기 실행 작업 전용 옵트인 Anthropic Resumable Messages Beta(`rust/lattice-backends/src/anthropic_resumption.rs`, `anthropic.rs`)를 제공합니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

Rust 워크스페이스는 `L0`–`L4` + `Dev` 6계층에 걸쳐 책임을 명시한 41개 크레이트로 구성됩니다. `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기·`FitPlanner`(`POST /models/fit`)·DFlash-2 투기 디코딩(`--spec-type draft-dflash2`)·`MmprojCompatCache`, `lattice-harness`는 정책 기반 실행 조정, `lattice-render::spatial::glb`는 외부 의존성 없는 바이너리 glTF 2.0 내보내기, `lattice-search::graph_layout`은 결정적 3D 공간 레이아웃 및 `snapshot_id`, `lattice-chat::pipeline::spatial`은 `event: retrieval_edges` SSE 빔 스트리밍, `lattice-host::gateway::spatial`은 `GovernedSandbox` 내부의 SHA-256 TOFU 고정 Blender 5.3.1 `.blend` 내보내기를 포함한 12개 `/api/spatial/*` 라우트를 담당합니다. 모델은 명시적으로 설치하고 SHA-256을 검증해야 하며 조회 중에는 다운로드하지 않습니다.

Brain 저장소는 `KG_DB_FORMAT_VERSION = 5`입니다(16.0.0은 4). 이전 저장소는 사본을 만들고 검증한 뒤에 업그레이드하며, 사본이 없으면 열지 않습니다. `spatial_bookmarks`와 `spatial_export_jobs`는 트리거 없는 순수 추가형 테이블(결정적 `graph_revision(conn)` 사용)로 `.latticebrain` 아카이브 복원 호환성을 그대로 보존합니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

## 파일이 검색 결과가 되기까지

```mermaid
flowchart LR
    client["웹 스튜디오, 데스크톱, CLI, 확장 프로그램"]
    host["lattice-host<br/>제품 API와 요청 검사"]
    ingest["수집<br/>문서를 파싱하고 청크로 나눔"]
    store[("SQLite<br/>출처, 청크, 그래프")]
    search["검색<br/>키워드, 벡터, 그래프"]
    chat["대화<br/>문맥 수집과 인용 근거 검사"]
    compute["모델 연산<br/>직접 HTTP 호출 또는 Python 워커"]

    client --> host
    host -->|자료 추가| ingest
    ingest -->|GraphWriter| store
    host -->|검색| search
    host -->|질문| chat
    search -->|읽기| store
    chat -->|문맥 찾기| search
    chat -->|답변 생성| compute
```

1. **자료 추가.** `lattice-ingest`가 가져오기 요청을 받아 파일 형식(`.hwpx`·`.hwp` 5.0 포함)을 감지하고 워크스페이스 범위를 확인합니다. `lattice-ingest-pipeline`는 최대 4,000,000자까지 문서를 전체 파싱(`native_parse_full`, 순수 Rust OWPML `.hwpx`·OLE2/CFB `.hwp` 5.0 파서와 37개 확장자 32 MB 폴더 감시 상한 포함)해 출처 위치를 가진 청크를 만들고, 다시 가져올 때 바뀌지 않은 청크를 재사용합니다. 그래프 쓰기는 `lattice-graph-store`의 단일 라이터 `GraphWriter`를 거칩니다.
2. **검색.** `lattice-search`이 로컬에서 BM25F 키워드 검색을 처리하며 벡터·하이브리드·시간 순위·재순위·근거 검증·문맥 조립 엔진을 함께 가집니다. `lattice-retrieval`은 그 위에서 HTTP 표면을 제공합니다. 하이브리드 검색에는 임베딩과 그래프 관계도 쓰입니다. `lattice_ingest::jobs`가 백그라운드 임베딩 큐를 처리하고, 네이티브 HNSW가 벡터를 찾습니다. Global GraphRAG는 넓은 범위의 질문에 그래프 커뮤니티를 검색합니다.
3. **질문.** `lattice-chat`이 문맥을 찾고 설정된 모델로 답변을 생성합니다. 근거 검사는 답변의 주장과 출처를 대조합니다. 화면에 표시된 인용을 열면 근거를 확인할 수 있습니다.

## 수정할 코드 찾기

| 수정하려는 영역 | 시작 위치 |
| --- | --- |
| 화면, 탐색, 번역 문구 | [`frontend/src`](../../frontend/src/) |
| API 라우팅과 워커 실행 | [`lattice-host`](../../rust/lattice-host/) |
| 파일 가져오기 라우트와 권한 검사 | [`lattice-ingest`](../../rust/lattice-ingest/) |
| 문서 파싱, 청크 분할, 폴더 감시와 증분 동기화 | [`lattice-ingest-pipeline`](../../rust/lattice-ingest-pipeline/) |
| 검색 엔진: BM25F, 네이티브 HNSW, 벡터, 하이브리드, 시간 순위, 재순위, 근거 검증, 문맥 조립과 RAG 평가 | [`lattice-search`](../../rust/lattice-search/) |
| 검색·기억·브레인·지식 그래프 HTTP 표면과 대화 | [`lattice-retrieval`](../../rust/lattice-retrieval/) · [`lattice-chat`](../../rust/lattice-chat/) |
| 그래프 쓰기, 저장소, 인덱싱 작업 | [`lattice-graph-store`](../../rust/lattice-graph-store/) · [`lattice-store-api`](../../rust/lattice-store-api/) · [`lattice_ingest::jobs`](../../rust/lattice-ingest/src/jobs/) |
| 에이전트 실행과 중단 후 재개 가능한 워크플로우 | [`lattice-agent` 구조](crates/lattice-agent-ARCHITECTURE.md) |
| 하네스 계약, 추론 관문, 실행 조율 | [`lattice-harness-api`](../../rust/lattice-harness-api/) · [`lattice-harness`](../../rust/lattice-harness/) |
| 네이티브 엔진 사이드카 프로토콜, 시퀀스, 샘플러, 전문가 캐시 | [`lattice-engine`](../../rust/lattice-engine/) |
| 메모리 원장, 압력 사다리, 전력 스케줄러, CPU 거버너, 엔진 슬롯 | [`lattice-base`](../../rust/lattice-base/) |
| 외부로 나가는 HTTP 클라이언트와 허용 규칙 | [`lattice-egress`](../../rust/lattice-egress/) |
| SQLite 풀, IPC 계약, 텍스트 처리와 코드 파싱 | [`lattice-base`](../../rust/lattice-base/) · [`lattice-ipc-proto`](../../rust/lattice-ipc-proto/) · [`lattice-text`](../../rust/lattice-text/) · [`lattice-code-grammar`](../../rust/lattice-code-grammar/) |
| ONNX 모델, 샌드박스, 네이티브 컴퓨터 조작, 역할 통신 | [`lattice-rag`](../../rust/lattice-rag/) · [`lattice-sandbox`](../../rust/lattice-sandbox/) · [`lattice-computer`](../../rust/lattice-computer/) · [`lattice-ipc`](../../rust/lattice-ipc/) |
| 워크스페이스 기능, 변경 제안, 도구, 모델 설정 | [`lattice-platform-agent` 구조](crates/lattice-platform-agent-ARCHITECTURE.md) · [워크스페이스·관리·아카이브·공유·공용 상태](crates/lattice-platform-ARCHITECTURE.md) |
| 하드웨어 정보와 결정적 벤치 | [`lattice-sys`](../../rust/lattice-sys/) · [`lattice-bench`](../../rust/lattice-bench/) |
| 인증, 감사, 거버넌스와 문서 내보내기 | [`lattice-auth`](../../rust/lattice-auth/) · [`lattice-render`](../../rust/lattice-render/) |
| 데이터 폴더 암호화, 기기 키, 복구 코드 | [`lattice-vault`](../../rust/lattice-vault/) |
| 팩: 계약, 호스트 프로세스, 설치와 승인 | [`lattice-plugin-api`](../../rust/lattice-plugin-api/) · [`lattice-plugin-host`](../../rust/lattice-plugin-host/) · [`lattice-packs`](../../rust/lattice-packs/) · [팩 만들기](../../plugins/PACKS.md) |
| 음성 대화, 회의 기록과 그 모델 | [`lattice-inferd`](../../rust/lattice-inferd/) |
| 내 기기 연결과 동기화 | [`lattice-sync`](../../rust/lattice-sync/) |
| 데스크톱 조작: 판단과 시스템별 구현 | [`lattice-control-core`](../../rust/lattice-control-core/) · [macOS](../../rust/lattice-desktop-macos/) · [Windows](../../rust/lattice-desktop-windows/) · [Linux](../../rust/lattice-desktop-linux/) |
| 업무 명세, 결정, 만약에 시나리오와 추출 | [`lattice-knowledge`](../../rust/lattice-knowledge/) |
| 워커 연산과 엔진 어댑터 | [`latticeai/worker_app.py`](../../latticeai/worker_app.py) · [`lattice-backends`](../../rust/lattice-backends/src/runtime/) |
| 웹 스튜디오 외의 클라이언트 | [데스크톱 셸](../../src-tauri/) · [VS Code](../../vscode-extension/) · [브라우저 캡처](../../browser-extension/) |

[41개 크레이트 역할 및 변경 영향도 가이드](CRATE_MAP.md) · [Rust 워크스페이스 매니페스트](../../rust/Cargo.toml) · [개발 가이드](DEVELOPMENT.md)

## 추론 실행 주체와 취소

호스트가 요청마다 사용자, 공간, 실행 ID, 기한, 취소 신호를 하나의 `ExecContext`에 묶습니다. 역할별 클라이언트와 검증기는 같은 예산과 `InferencePort`를 사용합니다. 호스트가 읽은 설정은 요청 중에 바뀌지 않습니다. `/agent/llm`은 Rust 호환 경로로 유지합니다. 도구는 표면별 허용 목록과 입력 스키마로 제한합니다.

백엔드 서버 관리자가 자식 프로세스를 소유합니다. 실행 파일 탐색, 실행 인수 구성, LM Studio 처리는 `runtime/servers/` 아래로 분리했습니다. `runtime_api.rs`가 라우팅과 권한 검사를 담당하며 준비·생성·인식 처리기가 같은 검사를 사용합니다. 오케스트레이터는 단계 전이와 예산을 관리하고 검색·기억, 이력 조립, 종료 판정은 별도 모듈에 둡니다.

`InferenceGateway`는 재시도, 추론 단계, 후보 생성마다 실행 가능 여부를 검사합니다. 예상 입력·출력 토큰을 예약하고 사용량이 보고되면 정산합니다. 로컬 추론은 실행 컨텍스트의 자원 포트를 통해 KV 메모리를 예약하며 호스트가 메모리 원장을 연결합니다. 추정치는 토큰당 256 KiB입니다. `InferenceGovernor`에는 시도당 비용 상한 필드도 있으며 단위는 모델 프로필 통화의 백만분의 일입니다. 값이 설정되어 있지 않아 비용 상한은 적용되지 않습니다.

슬롯 관리자는 작업이 중단될 때 동기적으로 회수하는 `abandon`을 구현합니다. 통합 관리자는 임대 ID를 대조해 오래된 해제 요청을 무시합니다. MLX는 사용자, 작업 공간, 세션, 캐시 키를 해시한 값을 받습니다. 모델이나 범위가 바뀌면 이전 텍스트·이미지 캐시를 비웁니다. 스트림은 최대 16개 조각을 보관하며 전송이 30초간 멈추면 종료합니다. 서로 다른 세션 식별자가 없는 기존 호출은 기본 범위를 공유합니다.

## 실행과 데이터 경계

- **네이티브 런타임.** 마크다운 수집과 키워드 검색은 Python 워커를 끈 상태에서도 동작합니다. PDF 텍스트 추출, DOCX, XLSX, PPTX, PDF 생성, 그리고 ONNX Runtime 기반 텍스트·이미지 임베딩과 텍스트 재랭킹도 Rust에서 처리합니다. 음성 전사와 PDF 파싱도 네이티브입니다. Python 워커는 Apple Silicon의 MLX 추론만 맡으며, 실행기는 `LATTICEAI_ENABLE_MLX=1`일 때만 설치합니다. 호스트가 워커에 전달할 수 있는 여섯 경로는 [워커 허용 목록](../../rust/fixtures/worker_allowlist.json)에 있습니다. llama.cpp나 vLLM의 마지막 모델을 내리면 호스트가 띄운 서버 프로세스도 종료합니다.
- **승인.** 호스트가 인증과 워크스페이스 범위를 검사합니다. 기존 사용자 파일 변경에 승인이 필요하면 검토 센터를 거칩니다. 워크플로우 실행 상태를 저장하므로 재시작 후에도 승인 대기 단계를 포함해 이어갈 수 있습니다.
- **업무 가르치기 및 What-If.** `lattice-knowledge::task_spec`이 소유자 전용·버전 관리 업무 명세를 저장하고 소유자 교정(단위·ISO 날짜·경칭·인용)을 일반화하며 난독화된 한/영 문서 속 지시를 거부합니다. 리비전은 시험 사례를 통과해야만 활성화됩니다. `lattice-retrieval`이 `/api/brain/task-specs/*`와 `/api/brain/whatif/*`를 제공하고 필드를 원문 문장과 대조하며 숫자를 정확한 십진수로 확인합니다(`lattice-knowledge::numeric`, `ComputedReceipt`). 웹 스튜디오는 `TaughtTaskStudio`와 `WhatIfPanel`에서 전체 저작 UI를 제공합니다. 활성 규칙은 `skill.*` 패키지로 투영되어 에이전트 카탈로그·하네스 레지스트리·MCP가 읽되 설치 스킬을 가리지 못합니다. `lattice-render::xlsx`는 정확한 고정소수점 셀과 근거 시트를 담은 다중 시트 통합 문서를 씁니다.
- **저장과 네트워크.** 실행 중인 그래프는 SQLite에 저장합니다. 기본 네트워크 정책은 로컬 전용입니다. 클라우드 모델은 명시적 옵트인으로 활성화하며 OS 키체인(`KeychainSecretStore`) 및 `0600` 원자적 폴백 기반 `POST/DELETE /api/cloud/config`로 설정하고 외부 전송 제어를 거칩니다. 암호화된 `.latticebrain` 파일로 내구 워크플로·하네스 기억 사이드카 데이터베이스까지 포함해 백업과 복원을 할 수 있습니다.

[그래프 스키마](kg-schema.md) · [신뢰 모델](TRUST_MODEL.md) · [모델 설정](MODEL_POLICY.md) · [워크플로우 스튜디오](WORKFLOW_DESIGNER.md)

## 네이티브 하네스와 모델 경계

`lattice-harness-api`는 공용 인터페이스를, `lattice-harness`는 실행 조율과 메모리·평가를 담당합니다. 모델 백엔드·검색·샌드박스·컴퓨터 조작·IPC는 각각의 Rust 크레이트에서 구현합니다. Unix는 비공개 역할별 소켓에서 운영체제 피어 자격 증명을 검사합니다. Windows는 호스트 내부의 프레임 채널만 사용하고 소켓 파일이나 TCP 포트를 열지 않습니다. 두 방식 모두 역할별 운영체제 프로세스 분리를 뜻하지 않습니다. 코드 실행은 하나의 제어 평면을 거칩니다. `lattice-harness::sandbox::GovernedSandbox`가 플랫폼 실행기에 `SandboxIsolation` 계획을 묻고, 파일 시스템·네트워크·프로세스 제한 격리가 강제되지 않으면 실행을 거부합니다(`sandbox_denied`). 백엔드는 macOS의 Seatbelt, Linux의 bubblewrap과 seccomp-bpf 필터, Windows의 Job Object와 실행별 AppContainer입니다. 결과에는 적용된 격리, 분류된 위반, 스풀링된 출력 핸들이 포함됩니다. 자세한 내용은 [코드 샌드박스](SANDBOX.md)를 참고하세요. Apple은 `sandbox-exec`를 지원 중단으로 표시했습니다. Lattice는 메타데이터 읽기를 실행 루트로 제한한 Seatbelt를 유지하고, `sandbox-exec`가 사라지면 실행을 거부하며, Developer ID 서명이 갖춰지면 서명된 App Sandbox XPC 헬퍼로 이전할 계획입니다([지원 중단 대응 계획](SANDBOX.md#macos-seatbelt)).

하네스는 기본으로 켜져 있습니다. 한 릴리스 동안 `LATTICEAI_LEGACY_INFERENCE=1` 또는 `LATTICEAI_HARNESS=0`으로 끌 수 있는 비상 스위치를 둡니다. `lattice-harness-api::exec`의 `ExecContext`는 요청 신원, 워크스페이스 범위, 우선순위, 토큰·도구 예산, 취소를 담습니다. `lattice-harness::model_gateway::InferenceGateway`는 호출을 받아들이고, 라우팅하고, 안정된 접두사로 프롬프트를 컴파일하고, 샘플링 값을 정하고, 반복 루프를 감지하면 한 번 다시 시도한 뒤 `InferenceEvent`를 기록합니다. 하네스가 켜져 있으면 네이티브 모델 런타임의 비스트리밍과 스트리밍 생성(`/agent/llm`, `/worker/llm/stream`, 문서 추출)이 모두 이 관문을 거칩니다. `lattice-backends::runtime::delegate`가 로드된 모델을 `ModelBackend`로 감싸 소비자 중단과 스트림 중 `OutputGuard` 반복 루프 중단을 반영하고 최근 `InferenceEvent` 256개를 보관하며, `lattice-host`가 시작할 때 관문을 설치합니다. 에이전트 직접 전송도 `GatewayCompletionTransport`로 관문을 거칠 수 있습니다. 채팅도 같은 관문을 거칩니다. 하네스가 켜져 있으면 `lattice-host`가 `lattice-harness::gateway_factory::GatewayFactory` 위에 만든 `lattice-chat::ChatInference`를 설치하므로, 로컬 엔진 채팅 스트림(llama.cpp, Ollama, oMLX, 근거 기반 RAG와 문서 답변 포함)과 OpenAI 호환 클라우드 어댑터가 호출자 신원과 워크스페이스를 담은 `ExecContext`로 매 턴을 열고, 최근 채팅 `InferenceEvent` 256개가 보관됩니다. 이미지를 담은 MLX 요청도 같은 관문을 거칩니다. 이미지는 사용자 차례의 `ContentPart::Image`로 실리고, 런타임은 MLX 호출 동안에만 임시 PNG 파일을 만들었다가 지웁니다. 로컬에 로그인한 CLI로 답하는 클라우드 제공자(`cli_oauth`)도 `ModelBackend`로 감싸 관문을 거칩니다. 런타임과 채팅의 모든 모델 호출은 `gateway` 또는 `direct`로 집계되어 `/host/metrics`의 `lattice_inference_calls_total{surface, path}`로 내보내지며, 하네스가 켜져 있으면 `direct` 값은 0에 머뭅니다. 하네스를 껐을 때만 쓰는 채팅 대체 경로는 R7 `direct-llm-transport` 규칙이 추적합니다. 백그라운드 작업은 `lattice-base::resource::tasks`로 시작합니다. 비동기 태스크와 스레드마다 이름이 붙고, 스레드 이름은 `lattice-<이름>`이며, 프로세스 등록부가 이름별 실행 중·시작 횟수를 세어 `/host/metrics`(`lattice_tasks_live`, `lattice_tasks_started_total`)로 보여 줍니다. 모든 HTTP 요청은 라우팅 전에 `lattice-host::gateway::exec_layer`에서 자기 `ExecContext`를 받습니다. 주체는 검증된 세션에서 정합니다. 호스트가 로컬 소유자를 신뢰하면 로컬 소유자이고, 그렇지 않으면 `anonymous`이며, 요청 헤더로는 정하지 않습니다. 루트 워크스페이스는 `personal`입니다. 우선순위는 `Interactive`이고 `/mcp`에서는 `Agent`이며, `x-lattice-priority` 헤더로는 낮추기만 할 수 있습니다. 실행 ID는 `x-lattice-run-id`로 돌려줍니다. 클라이언트가 마지막 프레임 전에 응답을 버리면 이 범위는 취소됩니다. 채팅 차례는 이 범위 아래에서 관문 문맥을 만들므로(`ExecContext::new_under`), 클라이언트가 떠나면 별도 태스크로 도는 답변 생성도 멈춥니다. `ExecContext::scoped`와 `lattice-base::resource::ExecSpawn::spawn`은 문맥이 취소되면 끝나는 작업을 실행하고, 취소된 `CancelHandle`은 자신과 하위 핸들의 대기자를 모두 깨웁니다. 예외는 상태 확인, 메트릭 수집, 정적 셸 자산뿐입니다. 예외 목록은 `EXEMPT_ROUTES`에 있으며, 시험이 그 목록이 덮을 수 있는 문서화된 OpenAPI 경로를 고정합니다. `build_router`는 봉인된 `HarnessRouter`를 돌려주고, `serve_gateway`는 이 라우터만 받습니다. R8 `unscoped-http-server` 규칙은 관문과 내부 지연 워커 전달기 밖의 `axum::serve`를 차단합니다. R1 모델 엔드포인트, R2 엔진 프로세스, R3 ONNX 세션, R4 비관리 태스크, R5 HTTP 클라이언트, R6 맨 경로 등록, R8 범위 없는 서버 규칙은 모든 크레이트에서 차단하며, `cargo xtask harness-boundary`가 추적 경고로 보여 주는 것은 R7 하네스 끔 대체 경로뿐입니다. 검사는 인라인 `#[cfg(test)]` 모듈과 `#[cfg(test)] mod 이름;`으로 선언된 파일을 건너뜁니다. `lattice-backends`, `lattice-ingest`, `lattice-auth`, 성능 측정기를 제외한 모든 외부 HTTP 클라이언트는 `lattice-base::inference::http_client::HttpClientSpec`으로 만듭니다. 각 명세는 용도(모델 제공자, 로컬 워커, 로컬 서비스, 로컬 브리지, MCP 서버, 웹 가져오기, 모델 내려받기)와 리디렉션·프록시·시간 제한 정책을 밝힙니다. R5 `http-clients` 규칙은 가져온 `Client` 이름으로 부르는 빌더를 포함해 다른 방식의 클라이언트 생성을 모든 크레이트에서 차단합니다. `lattice-base::resource`는 측정한 호스트 메모리로 엔진 슬롯과 BM25 사이드카 캐시 크기를 정하고, `cargo xtask layers`는 크레이트가 더 낮은 계층에만 의존하는지 검사합니다.

내장 엔진(`ort`, `whisper`, `pdfium`)은 `EmbeddedSlot`으로 로드합니다. 전용 로드 잠금으로 로드를 직렬화하고, 가중치가 준비된 뒤에만 슬롯에 기록하므로 상태 조회와 `acquire()`는 로더를 기다리지 않습니다. 로드가 취소되면 시작 플래그를 되돌리고 취소 사실을 보고하며, 로드 중에 엔진을 끄면 결과를 버립니다.

텍스트 임베딩·재랭킹과 같은 벡터 공간을 사용하는 이미지·텍스트 인코더는 ONNX Runtime에서 실행합니다. 설치 시 검증된 모델 파일만 로드하고 이전 모델의 인덱스는 새 모델과 섞지 않습니다. 텍스트 모델이 없으면 키워드 검색을 유지하고, 이미지 모델이 없으면 해당 기능을 사용할 수 없다고 표시합니다. Python 워커에는 일부 모델 관리와 연산만 남습니다.

## 로컬 진단과 검색

Studio에서 `/host/diagnostics/export`를 통해 JSON 진단 보고서를 내려받습니다. 플랫폼 정보, 캐시 통계, 민감 정보를 가린 최근 로그가 포함되므로 공유 전에 확인하세요. Rust 호스트는 로그를 순환 저장합니다. HNSW 그래프마다 별도 잠금을 사용하므로 증분 갱신 중에도 다른 데이터베이스를 조회할 수 있습니다. 캐시에서 제거한 그래프도 진행 중인 조회가 끝날 때까지 유지됩니다.

## 15.8.0 변경 사항

처음 열 때 SQLite 트랜잭션에서 기존 상태를 `workspace_fields`와 `workspace_entries`로 분리합니다. `workspace_os_state` 뷰에서 기존 읽기와 쓰기를 지원합니다. 이전 행은 `workspace_os_legacy`에 남습니다. 업그레이드 전에 백업하고 이전 버전으로 돌아갈 때 해당 백업을 복원하세요.

사용자, 세션, 초대, 권한, 훅, 에이전트, MCP, SSO, VPC 및 퍼널 상태는 비공개 `local_state.sqlite`의 버전별 행에 저장됩니다. 기존 JSON은 최초 읽기에서 가져오고 쓰기 시 호환용 복사본을 유지합니다. 세션 토큰은 해시 처리 후 저장합니다. 이 데이터베이스에는 인증 정보가 있어 공유용 Brain 내보내기에 포함하지 않습니다. 복구하려면 호스트를 종료한 뒤 데이터 디렉터리 전체를 백업하고 함께 복원하세요.

멀티 에이전트 실행 시 목표와 함께 참조 문구를 입력합니다. 실행 모델에 이 문구가 전달됩니다. 검증자가 인용한 빌더 답변의 모든 주장을 로컬 근거 엔진이 확인해야 출처 배지가 표시됩니다. 참조 문구의 진위는 사용자가 확인해야 합니다. 근거가 없거나 숫자가 다르면 검토가 필요합니다.
