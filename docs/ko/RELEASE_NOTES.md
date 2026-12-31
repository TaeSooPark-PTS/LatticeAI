[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../RELEASE_NOTES.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES.md)

# [v16.2.0 - Trusted Local Workspace] (2026-12-31)

Lattice AI 16.2.0은 유지보수 부담이 적은 로컬 모델 런타임 경험에 집중합니다. 읽기 전용 로컬 모델 자동 탐색(관리 폴더·Hugging Face 캐시·LM Studio·Ollama API·사용자 지정 폴더·명시적 옵트인 `~/Downloads`), 메모리 예산 기반 다중 모델 상주 및 LRU 자동 축출과 로드/언로드 직렬화, 모델별 메모리 점유율을 표시하는 로컬 모델 허브 UI, MLX 워커·OS 샌드박스의 읽기 전용 외부 모델 허용 목록, 장기 실행 작업용 옵트인 Anthropic Resumable Messages Beta를 추가합니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

[릴리스 노트](releases/RELEASE_NOTES_v16.2.0.md).

# [v16.1.3 - Trusted Local Workspace] (2026-12-30)

Lattice AI 16.1.3은 샌드박스 네트워크 격리와 데스크톱 실행 경로를 강화하고, 백엔드·워커 오류 처리를 정교화하며, GitHub Actions 릴리스 캐시 밀림을 해결하고, 사용자 선택형 CRAG 웹 검색 폴백과 저재현율 턴용 로컬 LLM 의미 쿼리 재작성을 추가합니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

[릴리스 노트](releases/RELEASE_NOTES_v16.1.3.md).

# [v16.1.2 - Trusted Local Workspace] (2026-12-29)

Lattice AI 16.1.2는 로컬 작업공간의 보호와 메모리 사용량을 개선합니다. 작업공간 상태를 SQLite의 개별 레코드로 읽고 쓰고, 검토 건수는 한 스냅샷을 사용하며 검색의 중복 점수 버퍼를 줄입니다. 파일 제안은 정확한 원본과 작업공간 소유권을 확인하고, 클라우드 요청은 저장된 로컬 전용 정책을 완화할 수 없으며, 중단된 복원은 복구 자료를 보존합니다. 한국어 키워드 분석, 모델 수명 주기, 채팅 문맥 제한과 데스크톱 입력·트레이 동작도 개선했습니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

Linux 데스크톱의 단일 인스턴스 플러그인은 `zbus`와 `zbus_macros`를 5.19.0에서 5.19.1로 올려 RUSTSEC-2026-0724를 해결합니다. 네이티브 Linux 데스크톱과 비밀 저장소는 이미 수정된 `zbus` 6.9.0을 사용합니다. 두 경로 모두 유지합니다.

[릴리스 노트](releases/RELEASE_NOTES_v16.1.2.md).

# [v16.1.1 - Trusted Local Workspace] (2026-12-27)

Lattice AI 16.1.1은 **Trusted Local Workspace** 계열의 보안 릴리스입니다. 서명, JSON, 글꼴 라이브러리를 알려진 취약점이 없는 버전으로 올립니다. 한 컴퓨터에서 여러 계정을 쓸 때 각 계정의 기록도 서로 분리합니다. 기기 키, 서명, 저장된 데이터는 그대로 쓸 수 있고 Brain 저장소도 `KG_DB_FORMAT_VERSION = 5` 그대로입니다. 16.1.0의 기능은 모두 그대로 있습니다. [16.1.0 릴리스 노트](releases/RELEASE_NOTES_v16.1.0.md)를 보세요.

[릴리스 노트](releases/RELEASE_NOTES_v16.1.1.md).

# [v16.1.0 - Trusted Local Workspace] (2026-12-27)

Lattice AI 16.1.0 **Trusted Local Workspace**는 앱이 저장하고 실행하고 내보내는 것을 더 쉽게 확인하게 합니다. 에이전트 실행을 되돌릴 수 있고, 무언가를 바꾸는 단계는 모두 감사 기록에 증거가 남습니다. 라이브러리의 서명된 팩 47개는 macOS와 Linux에서 샌드박스로 실행됩니다. 음성 대화와 회의 기록은 컴퓨터 안에서 처리합니다. 결정 장부, 과거 날짜에 묻기, 만약에 분기는 근거를 그때 모습 그대로 보관합니다. 데이터 폴더를 암호화하고 내 컴퓨터 두 대를 연결할 수 있습니다. Brain 저장소는 `KG_DB_FORMAT_VERSION = 5`로 바뀝니다. 이전 저장소는 사본을 만들고 검증한 뒤 업그레이드하며, 업그레이드한 저장소는 16.0.0에서 열 수 없습니다.

[릴리스 노트](releases/RELEASE_NOTES_v16.1.0.md).

# [v16.0.0 - Spatial Intelligence Studio] (2026-12-20)

Lattice AI 16.0.0은 **Spatial Intelligence Studio**를 도입합니다. 10개 웹 스튜디오 전 화면 UI/UX 전면 개편, Blender 5.3.1 결정론적 `.glb` 7종 기반 Three.js PBR 3D 지식 탐색기, 실시간 채팅 `event: retrieval_edges` SSE 검색 빔 시각화, 순수 Rust `.glb` 및 OS 강제 샌드박스 Blender 5.3.1 `.blend` 내보내기(`/api/spatial/*` 12개 엔드포인트), **Muse Glimmer 1.5 (30B, Apache 2.0)** + **DFlash-2** 투기 디코딩(`--spec-type draft-dflash2`) 및 `POST /models/fit`·`MmprojCompatCache`, Python 워커 없이 동작하는 네이티브 `ChatWorker` 라우팅과 종료 시 `llama-server` 완전 회수, 그리고 28개 크레이트 역할·변경 영향도 지도(`docs/ko/CRATE_MAP.md`)를 제공합니다. 기존 Brain 데이터는 `KG_DB_FORMAT_VERSION = 4`를 유지하며 트리거 없는 추가형 공간 테이블만 더합니다.

[릴리스 노트](releases/RELEASE_NOTES_v16.0.0.md).

# [v15.9.0 - Lean 28-Crate Core & Native Engine] (2026-12-14)

Rust 워크스페이스는 책임을 명시한 28개 크레이트로 구성됩니다. `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기와 라우팅, `lattice-harness`는 정책에 따른 실행 조정을 담당합니다. Studio, CLI, 데스크톱과 확장은 Rust 호스트를 사용하며 Python은 선택적인 MLX 연산 워커로 유지됩니다. 모델은 명시적으로 설치하고 SHA-256을 검증해야 하며 조회 중에는 다운로드하지 않습니다.

이번 릴리스는 모든 소스 언어를 점검하고 미사용 프런트엔드 내보내기와 이전 CSS, 워커 래퍼, 편집기 쓰기 헬퍼, 사용하지 않는 벤더 번들과 Cargo 의존성을 제거합니다. 등록된 브라우저 핸들러, 운영자 벤치마크, 복구 경로와 네이티브 엔진 API는 유지합니다. 이 정리로 기존 Brain 데이터의 새 마이그레이션은 필요하지 않습니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

[릴리스 노트](releases/RELEASE_NOTES_v15.9.0.md).

# [v15.8.0 - Verified Runtime & Studio] (2026-12-13)

사용자, 세션, 초대, 권한, 훅, 에이전트, MCP, SSO, VPC 및 퍼널 상태는 비공개 `local_state.sqlite`의 버전별 행에 저장됩니다. 기존 JSON은 최초 읽기에서 가져오고 쓰기 시 호환용 복사본을 유지합니다. 세션 토큰은 해시 처리 후 저장합니다. 이 데이터베이스에는 인증 정보가 있어 공유용 Brain 내보내기에 포함하지 않습니다. 복구하려면 호스트를 종료한 뒤 데이터 디렉터리 전체를 백업하고 함께 복원하세요.

멀티 에이전트 실행 시 목표와 함께 참조 문구를 입력합니다. 실행 모델에 이 문구가 전달됩니다. 검증자가 인용한 빌더 답변의 모든 주장을 로컬 근거 엔진이 확인해야 출처 배지가 표시됩니다. 참조 문구의 진위는 사용자가 확인해야 합니다. 근거가 없거나 숫자가 다르면 검토가 필요합니다.

승인 카드에서 입력 단가를 지정하면 계획 텍스트의 예상 비용과 도구 단계 수가 표시됩니다. 실행 상세에서 같은 실행의 trace.v2 파일을 선택하면 현재 체크포인트와 상태, 시도 횟수 및 영수증 수를 비교합니다. 재생 중 도구를 실행하지 않습니다. 설정에서 네트워크 접근 범위를 확인하고 워크스페이스별 전송 모드를 선택할 수 있습니다. 클라우드를 허용한 대화에서는 전송 전에 문맥을 미리 볼 수 있습니다.

한국어 인쇄물에는 [PP-OCRv5 인식 모델](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean)을 사용합니다. 호스트에 포함된 모델과 사전의 SHA-256을 확인하고 로컬에서 실행합니다. 가로쓰기 PNG와 JPEG 업로드 및 페이지당 JPEG가 하나인 스캔 PDF를 최대 8페이지까지 처리합니다. 페이지별 최대 64줄이며 복잡한 레이아웃이나 인식 신뢰도가 낮은 페이지는 직접 확인하세요.

선택 영역 설명 명령은 파일 이름과 선택한 코드를 인증된 `/agents/api/code/outline`에 보냅니다. Rust 문법 분석기가 반환한 행 범위에 맞춰 대화 모델에 인라인 인용을 요청합니다. 모델이 제시한 행 번호를 원문과 대조하세요.

Studio에서 진단 보고서를 내려받아 캐시 통계와 민감 정보를 가린 최근 로그를 확인할 수 있습니다. 공유 전에 내용을 검토하세요. HNSW는 그래프별 잠금과 증분 갱신을 사용합니다.

처음 열 때 SQLite 트랜잭션에서 기존 상태를 `workspace_fields`와 `workspace_entries`로 분리합니다. `workspace_os_state` 뷰에서 기존 읽기와 쓰기를 지원합니다. 이전 행은 `workspace_os_legacy`에 남습니다. 업그레이드 전에 백업하고 이전 버전으로 돌아갈 때 해당 백업을 복원하세요.

Chrome에서 확장 ID를 확인한 뒤 macOS 또는 Linux에서 `ltcai pair-browser EXTENSION_ID`를 실행하세요. 이 명령은 해당 ID만 허용하는 Native Messaging 호스트를 등록합니다. 저장된 포트가 없으면 확장은 시작할 때마다 `~/.ltcai/host.json`에서 루프백 포트와 설치 토큰을 읽습니다. **연결 설정 저장**을 눌러 접근을 허용하세요. 자동 검색 토큰은 브라우저 저장소에 복사하지 않습니다. 수동으로 저장한 포트가 우선합니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.8.0.md).

# [v15.7.0 - Verified Runtime & Studio] (2026-12-13)

- 릴리스 CI·npm 호스트 설치·Linux 크레이트 커버리지: `scripts/verify_release_ci.mjs`가 체크아웃 트리 SHA 일치와 전체 CI 시도를 검증하고, `scripts/postinstall.mjs`와 `bin/ltcai.js`가 서명된 호스트 매니페스트와 버전별 캐시를 적용하며, `scripts/check_rust_ci.mjs`로 Linux 52/52 크레이트 커버리지를 검증하고 `dependency-audit.yml` SBOM과 `release.yml` Windows 서명 검사를 강화했습니다.
- 멀티 에이전트 격리·근거 기반 검증·클라우드 키 보안: `multi_agent_registry.rs`가 소유자/워크스페이스 고정 및 500ms SSE 해지를 적용하고, `multi_agent_verify.rs`가 역할 실행 모드 분리 및 근거·출처·도구 영수증·충돌 해결을 검증하며, `keyref.rs`가 키체인 재읽기 검증·명시적 파일 폴백(`0600`)·직렬화 저장·키 미승계·비밀 없는 `key_storage` 상태를 제공합니다.
- 실행 컨텍스트 통합·대형 모듈 분리·추론 거버넌스: `ExecContext`/`InferencePort` 주입과 불변 설정을 통합하고, `servers.rs`·`runtime_api.rs`·`orchestrator.rs`를 1,000줄 미만으로 분리했으며, 토큰/비용/KV 메모리 거버넌스와 100회 취소 복구 테스트를 추가했습니다.
- 한국어 수집·검색 품질·Studio UX: 합성 `.hwp`/`.hwpx` 코퍼스와 퍼징 타겟을 추가하고, 320개 질의 검색 Recall@5 `1.000`·MRR `0.919`(유출 0건) 및 오프라인 ONNX 평가를 연결했으며, Studio 잘림·OCR 대기·규칙 실패·XLSX 근거 시트·키보드 전용 제어 및 동의 기반 PostgreSQL 계획을 구현했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.7.0.md).

# [v15.6.0 - Complete Local Studio] (2026-12-12)

- 장문 문서 전체 파싱 및 네이티브 `.hwpx`/`.hwp`: `native_parse_full`(`4,000,000`자 상한, `64 MiB` 입력 한도, `truncated` 메타데이터, PDF 전체 페이지 추출)로 50,000자 하드 절단을 해제하고, `lattice-ingest-pipeline`에 순수 Rust `.hwpx`(OWPML XML 문단·표)와 `.hwp` 5.0(OLE2/CFB `BodyText/Section*` raw-deflate UTF-16LE) 파서를 추가했으며, 37개 감시 확장자의 기본 파일 상한을 `32 MB`로 상향하고 `lattice-ingest`에 `.hwpx`/`.hwp` MIME·매직 바이트 감지를 연결했습니다.
- 웹 스튜디오 전체 저작 UI 및 클라우드 API 키 설정: OS 키체인 기반 `POST /api/cloud/config`·`DELETE /api/cloud/config`와 `NetworkBoundaryPanel`의 `CloudProviderConfigForm`, 가르친 업무 전체 저작 스튜디오(`TaughtTaskStudio.tsx`: 생성·교정 규칙 초안·시험·활성화·롤백), **작업 → 워크플로우**의 `WhatIfPanel`을 추가하고 시스템 화면의 비활성 Postgres 확장 모드·프라이빗 VPC 카드를 제거했습니다(프론트엔드 커버리지 100.00% 유지).
- 업무 규칙 방어 강화·실시간 멀티 에이전트·신경망 RAG 평가: `lattice-core::task_spec::draft`의 난독화 한/영 간접 프롬프트 주입 방어와 단위·날짜·경칭·인용 단서 규칙 일반화를 강화하고, `lattice-platform-tools` 멀티 에이전트를 `WorkerClient::llm` 기반 실시간 로컬 모델 실행(미가용 시 결정론적 폴백)으로 연결했으며, `lattice-retrieval-eval`에 실제 비-해시 신경망 임베딩 평가 API를 추가했습니다.
- 패키징·Tauri 포트 폴백·안전 경계 주석: `npm install -g ltcai`용 SHA-256 검증 릴리스 바이너리 설치기(`scripts/postinstall.mjs`), 프로덕션 Tauri 루프백 범위(`127.0.0.1:4825..=4834`, 명시적 10개 CSP/권한 오리진) 자동 폴백, `scripts/check_no_comments.mjs`의 Rust `// SAFETY:` 및 `///`/`//!` 문서 주석 허용, VS Code 확장 설치 문서 최신화를 포함합니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.6.0.md).

# [v15.5.0 - Peak Local Engine] (2026-12-06)

- 로컬 LLM 엔진 및 멀티모달 Qwen4 35B A3B: 고정 `llama.cpp`와 `lattice-engine-sys` FFI를 `1.1.1`(빌드 `12977`, 커밋 `1579b0254`)으로 업그레이드하고, 멀티모달 **Qwen4 35B A3B**를 48 GB+ 플래그십 MoE 추천으로 편입(32 GB `Qwen3.8 27B` / `Gemma 4 26B A4B` 및 `Qwen3.6 35B A3B` 호환 유지)했으며, 분할 GGUF 보조 샤드 필터, Engram SSD 지연 오프로드(`--load-mode mmap --lazy-mode on --override-tensor per_layer_token_embd=CPU`), GGUF 헤더 검증 기반 동반 `--lora` 자동 감지를 추가했습니다(M5 32 GiB 실측: 한국어 장문 한자 `0/2,184`자, VLM 정상, 웜 TTFT 중앙값 `266.9 ms`, 프리필 `630.2 tok/s`, 디코드 중앙값 `34.62 tok/s`, 최대 `phys_footprint` `3.16 GB`).
- 기본 활성화 하네스 커널 및 `lattice-engine` FFI 사이드카: `ExecContext`, `InferenceGateway`, 봉인 `HarnessRouter`, `CapabilityStore`, `ReasoningPlanner`, `ConstraintPlanner`, `EngineArbiter`, `ComputeController`가 기본 추론 경로를 관장하며(`cargo xtask harness-boundary` 9개 규칙, 차단 위반 0건), 옵트인 `lattice-engine-sys`(`--features native-llama`) FFI 사이드카의 `llama-completion` 빌드 12977 동등성을 검증했습니다.
- MLX 프롬프트 캐시·적합 계획기·투기 디코딩: M5 Metal GPU에서 WP1.4 MLX 프롬프트 캐시(`Llama-3.2-3B-Instruct-4bit` 웜 TTFT p50 −58.8%, 재사용률 94.1%; `mlx_vlm` APC 추가), 퍼징 강화 `lattice-model-manifest` 헤더 파서, 한/영 422/503 대안 안내 `FitPlanner`, 밀집 모델 `ngram-simple` 투기 디코딩 기본값(코드 편집 3.96×, 72/72 동일), WP1.2 반복 루프율 `0/323`(`0.000%`)을 검증했습니다.
- 메모리 거버너·컴팩트 검색 및 52개 크레이트 분할: `lattice-resource`(`MemoryBudgetPlan`, `PressureLadder`, `MemoryLedger`, `CpuGovernor::spawn_cpu`), 평탄 HNSW/BM25 표현을 적용하고 52개 크레이트 전역에서 크레이트 간 재수출 호환층을 제거했습니다(임계 경로 70,106줄 / 22.7%, 계층 경고 0건). Phase 0 D4 KV 행렬과 macOS·Linux·Windows Phase 0 D5 할당자 벤치마크를 `docs/ko/PERFORMANCE.md`에 공개했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.5.0.md).

# [v15.4.0 - Teach by Example] (2026-12-03)

- 예시로 업무 가르치기: `lattice-core::task_spec`이 버전이 붙은 업무 명세(초안 → 시험 → 활성 → 은퇴, 소유자만 편집, 모델이 제안한 규칙 거부)를 저장하고, 시험 사례를 통과한 리비전만 활성화하며, 모든 실행에 리비전을 고정하고, 이전 활성 리비전으로 되돌립니다. 필드 판정기는 값을 원문 문장과 대조하고, 근거 없는 담당자는 ‘미정’으로 보고하며, 금액을 교차 확인하고, 문서 속 지시를 거부하며, 실패한 필드만 한 번 다시 시도합니다. `/api/brain/task-specs/*` 9개 경로를 OpenAPI 계약과 함께 제공하고, 정정은 `knowledge_corrections`에 기록하며, 활성 규칙은 `data_dir/task_skills` 아래 `skill.*` 패키지로 투영되어 에이전트 카탈로그·하네스 레지스트리·MCP에서 쓰입니다(이름이 겹치면 설치 스킬이 항상 우선). 웹 앱에는 롤백이 가능한 **작업 → 레시피 → 가르친 업무**가 추가됩니다.
- 숫자와 ‘만약에’: `lattice-core::numeric`이 천 단위 쉼표, 한글 단위(`천`, `만`, `억`, `조`), 회계식 음수와 부호를 근거 확인용 정확한 고정소수점 십진수로 정규화하고, `ComputedReceipt`가 Rust가 계산한 값을 1급 근거로 만듭니다. `lattice-core::scenario`와 `/api/brain/whatif/*`는 분기점과 순위를 계산하고 단위·통화가 맞지 않으면 유보하며, 시나리오는 사실 그래프와 분리된 `whatif_scenarios`에 저장됩니다. `lattice-render::xlsx`는 다중 시트 통합 문서, 자릿수별 숫자 서식을 쓰는 정확한 `Cell::Fixed` 값, 근거(Evidence) 시트를 추가합니다.
- 하네스: 약한 모델에는 캐스케이드 마지막 단계로 `ToolCallingMode::Guided`(번호 메뉴와 한 줄 인자, 필수 인자를 지어내지 않고 거부)를 쓰며, 표지 없는 평문 답을 최종 답으로 승격하지 않습니다. 측정 계약(`lattice-harness-api::measurement`)은 관찰 수·유효 기간·캐시 키와 함께 신호를 기록하고, 백엔드 프로버는 에이전트 파서로 번호 선택 시험을 채점합니다. `/harness/run`은 워크스페이스와 조회자를 해석해 다른 사용자의 비공개 문서가 검색되지 않게 하며, `skill.*` / `mcp.*` 카탈로그 도구가 하네스 레지스트리에 읽기 전용으로 투영됩니다.
- 내구 워크플로를 다른 모델에 넘길 수 있습니다. `kernel::workflow::handoff`가 완료 단계·열린 질문·근거 노드·승인 영수증을 SHA-256으로 결속한 `lattice.workflow.handoff.v1` 체크포인트를 만들고, `DurableWorkflowStore::accept_handoff`가 변조되었거나 다른 실행이거나 분기된 실행을 거부합니다.
- 기억과 검색: 하네스 기억의 승격과 강화된 대체는 `memory_reviews`에 대기했다가 승인 시에만 적용되며, 회상은 SQL에서 필터링하고 제한된 top-k를 유지합니다. 컬렉션 실행은 `collection_runs`(로컬 전용, 소유자당 128건)에 영속화되어 재시작 후에도 `change { first_run, changed, added, removed }`를 보고합니다. 구조 오버레이 노드는 `private` 가시성을 상속합니다.
- 수집: PDF 파싱이 중첩 폼 XObject를 순회하고 이미지 영역과 깨진 글리프를 세어 페이지와 문서를 텍스트·스캔·혼합·빈 페이지로 분류합니다. 스캔 페이지는 `LocalFilesState::with_ocr_provider`로 주입한 공급자에게 OCR을 요청합니다(OCR 엔진은 포함되지 않음). 폴더 작업은 계획과 페이지 커서를 체크포인트로 남기며, `job_resume`이 중단된 작업을 마지막 완료 경로 다음부터 이어 갑니다.
- 런타임: llama.cpp나 vLLM의 마지막 모델을 내리면 호스트가 띄운 서버 프로세스도 종료합니다(`process_released`). `ltcai`는 Apple Silicon에서 `LATTICEAI_ENABLE_MLX=1`일 때만 Python MLX 워커를 설치하고, 그 밖에서는 Python 프로세스 없이 실행됩니다. MLX 워커는 토큰을 증분 스트리밍하고, `mlx_vlm`에 시스템 프롬프트를 전달하며, temperature와 정지열을 적용하고, Metal 호출을 직렬화합니다. `.latticebrain` 백업은 이제 내구 워크플로·하네스 기억 데이터베이스와 장부 행 수를 담고, 체크섬 검증 후 복원 전 스냅샷을 남기고 복원합니다.
- 문서: 표면 패리티 표에서 은퇴한 Telegram 봇 열을 CLI와 MCP 표면으로 교체했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.4.0.md).

# [v15.3.1 - Native Runtime, Living Studio] (2026-12-02)

- 모든 샌드박스 실행이 Rust 하네스를 거칩니다. 새 `lattice-harness-api` `sandbox` 계약(`SandboxIsolation`, `SandboxReport`, `SandboxViolation`, `SandboxExecutor::isolation()`, `ExecResult.isolation` / `diagnostics`)과 `lattice-harness::sandbox::GovernedSandbox`가 파일 시스템·네트워크·프로세스 제한 격리를 강제할 수 없는 실행을 거부하고(`sandbox_denied`) 위반을 분류합니다. `GET /harness/status`가 `sandbox` 준비 상태를 보고합니다.
- Linux `bwrap`이 봉인된 `memfd`를 `--seccomp <fd>`로 전달해 실제 seccomp-bpf 필터(x86_64/aarch64)를 적용합니다. 15.3.0은 seccomp를 선언만 하고 필터를 전달하지 않았습니다. `loopback_only`는 전용 네트워크 네임스페이스를 유지하고, `max_output_bytes`를 넘는 출력은 핸들과 함께 스풀링합니다.
- Windows 자식 프로세스는 일시 중지 상태로 생성하고, 결과를 확인한 `AssignProcessToJobObject`가 성공한 뒤에만 재개합니다. 할당에 실패하면 자식을 종료합니다. 실행마다 별도의 AppContainer 프로필을 쓰며, 읽기·쓰기 루트에만 최소 ACL을 부여하고 실행 후 회수합니다. 네트워크가 거부되면 네트워크 capability를 부여하지 않고, 큰 출력은 스풀링합니다.
- `EmbeddedSlot::load()`는 `load_lock`으로 로드를 직렬화합니다. 가중치를 로드하는 동안에도 `snapshot()` / `acquire()`는 막히지 않고, 취소되면 drop 가드가 `starting`을 되돌리며, 로드 중에 엔진을 끄면 가중치를 버립니다. `EngineTogglesCard`는 토글 실패를 다시 시도할 수 있는 조치 가능한 오류 대화 상자로 보여 줍니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.3.1.md).

# [v15.3.0 - Native Runtime, Living Studio] (2026-12-02)

- `lattice-core`, `lattice-ingest`, `lattice-backends`, `lattice-harness`, `lattice-host` 전역에 완전 Rust 네이티브 런타임을 적용하고 `whisper-rs` + `symphonia` 음성 인식 및 `pdfium-render` 정밀 PDF·표 파싱을 추가했습니다. `lattice_brain/`과 `scripts/*.py`를 삭제하고 `latticeai/`를 명시적 On/Off 전용 6개 경로 Apple Silicon MLX 워커로 축소했습니다.
- `GET /harness/engines`, `POST /harness/engines/{engine}/{on|off}` 통합 엔진 제어 API와 `BrainVitalPill.tsx`, `System.tsx`, `HarnessPanel.tsx`의 엔진별 메모리·토글 UI를 구현했습니다.
- `rust/lattice-sandbox`에 Linux `bwrap` 및 Windows Job Object/AppContainer 실행기를 추가하고 `rust/xtask`(`cargo xtask`)로 정적·버전·릴리스 검사를 통합했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.3.0.md).

# [v15.2.1 - Native Runtime, Living Studio] (2026-12-01)

- macOS Apple Silicon DMG, VS Code 확장(`.vsix`), PyPI, npm 패키지와 함께 Windows NSIS(`.exe`) 및 MSI(`.msi`) Tauri 데스크톱 설치 관리자 자동 빌드(`.github/workflows/release.yml`의 `windows-installer` 작업, `src-tauri/tauri.windows.conf.json`)를 추가했습니다.
- `scripts/stage_release_assets.py`와 `scripts/validate_release_artifacts.py`에서 두 Windows 설치 관리자 형식의 `.sha256` 사이드카와 `SHA256SUMS-15.2.1.txt` 무결성 검증을 지원합니다.
- `output/release/v15.3.0` 릴리스 증빙을 재생성하고 매니페스트 및 영문·국문 문서를 `15.2.1`로 동기화했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.2.1.md).

# [v15.2.0 - Native Runtime, Living Studio] (2026-12-01)

- SHA-256 검증 모델 카탈로그, 모달리티 상태, 정책·긴급 정지·출력 검증 게이트를 갖춘 네이티브 ONNX 이미지 캡셔닝(`POST /harness/images/caption`)과 텍스트-이미지 생성(`POST /harness/images/generate`)을 추가했으며 텍스트 검색 독립성을 유지합니다.
- 구조화 `ActionableError` 계약과 백그라운드 모델 설치 진행률/취소 엔드포인트를 도입하고, 원시 HTTP 503/500이나 스택 트레이스를 노출하지 않는 통합 한/영 `ActionableErrorDialog`(실시간 진행률·SHA-256 검증·자동 재시도·비모델 원클릭 복구)를 제공합니다.
- 미사용 레거시 `latticeai/services/p_reinforce.py` 모듈을 제거하고 생성된 OpenAPI 타입을 갱신했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.2.0.md).

# [v15.1.0 - Native Runtime, Living Studio] (2026-12-01)

- 모델 백엔드, 검색, 메모리, 제한된 실행, macOS 조작, IPC, 평가를 통합하는 모델 독립형 Rust 하네스를 선택 기능으로 제공합니다.
- Python torch 검색 스택과 Python 포인터 조작 및 중복 도구 거버넌스를 제거했습니다. Rust 호스트가 ONNX Runtime으로 텍스트·이미지 임베딩과 텍스트 재랭킹을 수행합니다. 검증된 모델 파일을 명시적으로 설치한 뒤 새 모델에 맞춰 인덱스를 다시 만들어야 합니다. 이미지 검색은 지원하며 이미지 캡션은 지원하지 않습니다.
- 데스크톱을 Tauri 2.13과 대화상자 플러그인 2.9.0으로 올렸습니다. Linux GTK 의존성이 GHSA-wrw7-89jp-8q8g의 영향 버전 대신 glib 0.22.11을 선택하며, macOS와 Windows는 각 플랫폼의 네이티브 데스크톱 스택을 사용합니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.1.0.md).

# [v15.0.2 - Native Runtime, Living Studio] (2026-11-30)

- `src-tauri`의 Tauri 데스크톱 의존성 `serde_with`를 `3.17.0`에서 `3.25.0`으로 업데이트했습니다. ([PR #87](https://github.com/TaeSooPark-PTS/LatticeAI/pull/87))

[릴리스 노트](releases/RELEASE_NOTES_v15.0.2.md).

# [v15.0.1 - Native Runtime, Living Studio] (2026-11-30)

- Hugging Face 다운로드는 기본적으로 커밋을 고정하고, 확인 가능한 SHA-256 다이제스트를 검증합니다. 캐시된 모델은 오프라인에서 계속 로드할 수 있습니다.
- 로컬 추론 요청은 리디렉션을 포함해 HTTP와 HTTPS URL만 허용합니다. Python 워커의 Bandit 검사에서 B615와 B310이 해소되었습니다.
- 영어와 한국어로 한 페이지 개발자 안내서를 추가하고 두 README를 간결하게 정리했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v15.0.1.md).

# [v15.0.0 - Native Runtime, Living Studio] (2026-11-29)

- 10번째 Rust 크레이트 `lattice-render`(네이티브 `.docx`/`.xlsx`/`.pptx`/PDF 생성), 네이티브 PDF 텍스트 추출(`360.68x` 가속), 4개 Tree-sitter AST 청커, 직접 `llm_http`/`embed_http`, SQLite `cloud_budget_ledger`, Zero-Worker Supervisor 모드를 추가했습니다.
- `lattice-retrieval`에 SIMD `LATHNSW1` 벡터 영속성, Leiden 커뮤니티 탐지, 글로벌 GraphRAG(`/api/brain/communities`, `/api/search/global`), 서버 3D 그래프 레이아웃(`dim=3d`), `CommunitiesPanel.tsx`, `?node=` 딥링크 포커스, `730`일 연대기, rAF 채팅 버스트 병합을 적용했습니다.
- SQLite `durable_workflow_runs`, `MultiAgentRunner`(5역할 블랙보드 + 25개 네이티브 도구), 아웃바운드 MCP 클라이언트(`/mcp/servers/{id}/{discover,call}`), SSE 스트리밍, `/api/realtime/ws` 재생, SQLite `audit_events` SIEM 내보내기, ReactFlow DAG 스튜디오·선형 Myers diff, Python 워커 축소(`20 → 16` 라우트), 네이티브 `ltcai` CLI, Tauri 2.11 트레이/단축키/딥링크, v15 VS Code·브라우저 확장을 출시했습니다(`451` 경로 / `496` 오퍼레이션).

[릴리스 노트](releases/RELEASE_NOTES_v15.0.0.md).

# [v14.9.0 - Native Paths, Inspectable Runs] (2026-11-29)

- 벡터 HNSW(`lattice-retrieval`), 규칙 추출(`lattice-core::extract`), HTML/OOXML 파싱(`lattice-ingest::parse`), 2D 힘 기반 그래프 레이아웃(`graph_layout.rs`)을 네이티브 Rust로 전환했습니다(`10k` 벡터 p50 `22.78x`, 추출 `300/300` 동등성, `1,000`파일 수집 `3.27x`, `500`노드 캐시 레이아웃 p50 `0.285 ms`).
- 내구성 워크플로 실행 검사기(`RunInspector.tsx`, `StepTimeline.tsx`, `lattice.workflow.trace.v2` 트레이스 내보내기, `manual_retries_remaining` 3회 수동 재시도)와 저장된 검색/스마트 컬렉션(`collections_api`, `SavedCollections.tsx`, `SaveSearchButton.tsx`, `CommandPalette.tsx`)을 출시했습니다.
- 아카이브 가져오기를 기본 `merge`·`replace` 미리보기/확인 절차로 보호하고, 토큰 예산 예약/SSE/복원 경계, 공유 `CloudBudgetMeter`, 폴더 감시 일시중지/재개 타임라인 기록, 정확 `14.9.0` 릴리스 아티팩트 검증·서명을 적용했습니다.

[릴리스 노트](releases/RELEASE_NOTES_v14.9.0.md).

# [v14.8.0 - Safe Restore, Reliable Runs] (2026-11-29)

- 암호화 아카이브 병합은 기존 첨부를 보존하고, 같은 이름의 파일을 검증한 뒤 가져온 파일을 추가합니다.
- 워크플로 조건은 실행 입력과 완료된 단계 출력을 평가합니다. 승인 후에는 해당 단계를 실행하고 앞선 결과를 보존합니다.
- 워크스페이스를 전환하면 진행 중인 대화 요청을 취소하고 늦게 도착한 응답을 폐기합니다.
- Hub 모델은 선택한 리비전과 캐시 파일의 SHA-256 설정을 적용합니다. 관리 다운로드는 완료한 커밋을 기록합니다.
- 아카이브를 가져오면 네이티브 HNSW 캐시를 무효화해 복원된 벡터를 검색할 수 있습니다.
- 활동 화면은 백엔드 주소를 확인한 뒤 서버 전송 이벤트 연결을 엽니다.

[릴리스 노트](releases/RELEASE_NOTES_v14.8.0.md).

# [v14.7.0 - Private Scope, Verified Index] (2026-11-28)

워크스페이스 내 소유자 전용 `private` 문서·노트 격리와 소유자 범위 ID(`lattice-core`/`retrieval`/`ingest`/`platform` 및 Brain 수집 UI)를 추가했습니다. `datasets/rag_eval_v1.json` 기준 HNSW recall@10(`baseline=1.0000`, 5회 churn 라운드 `0.9991..0.9963`) 검증 후 `LATTICEAI_VECTOR_INDEX` 기본값을 `hnsw`로 전환하고, Hugging Face 리비전 고정 및 SHA-256/LFS 검증, 소형 모델 다중 근거 합성(`synthesis.rs`), 옵트인 Self-Model LLM 정제기(`LATTICEAI_SELF_MODEL_LLM_REFINER`), `desk::open_keys_in` snoozed 회귀 테스트, 거버넌스 허브 Brain Network 공유 UI를 출시했습니다.

상세 내용: [docs/ko/releases/RELEASE_NOTES_v14.7.0.md](./releases/RELEASE_NOTES_v14.7.0.md).

# [v14.6.0 - Within Your Scope] (2026-11-28)

`brain_event` 자동화는 이제 기본적으로 소유자 범위(`owner_scope: "self"`)로 동작합니다. `"workspace"` 범위는 다른 사람이 소유한 공유 항목에서만 실행되며, 개인 항목이나 대화 항목에서는 절대 실행되지 않고 워크스페이스 경계를 넘지 않습니다. 동료의 업로드를 감시하던 기존 다중 사용자 트리거는 **Workspace** 범위로 설정해야 합니다. 단일 사용자 설치에는 영향이 없습니다. 새 `source_types`·`title_contains` 필터가 UI 양식과 함께 추가되었습니다. 수정: 기각되거나 승인된 종합 제안이 `pending`으로 남아 재제안을 막던 문제(오래된 `effective_status`)를 고쳤습니다. Hugging Face 리비전 고정이 다운로드와 로드 경로에 실제로 적용되며(`LATTICEAI_HF_REVISIONS`로 재정의 가능), endpoint·token·revision을 떨어뜨리던 조용한 `TypeError` 재시도를 제거했습니다. 이미 받은 모델은 다시 고정되지 않으며, 고정되지 않은 저장소는 여전히 `main`을 사용합니다. 훅 카탈로그는 `executed`, `implementation`, `not_executed_reason` 필드로 실제 실행 여부를 정직하게 보고합니다.

상세 내용: [docs/ko/releases/RELEASE_NOTES_v14.6.0.md](./releases/RELEASE_NOTES_v14.6.0.md).

# [v14.5.0 - Living Automations] (2026-11-27)

`workflow_designer/triggers/`와 `GraphWriter` 수집 후크 기반의 실제 예약(`interval`) 및 브레인 이벤트(`brain_event`) 자동화, 검토 센터 초안 스테이징, 실제 `GET /workflows/api/triggers` `armed` 응답을 출시했습니다. 출처·신뢰 등급 기반 "최신" 랭킹과 인용 피드백 점수 조정을 도입하고, `POST /api/portability/vault` Markdown/Obsidian 볼트 내보내기(`431` 경로 / `474` 오퍼레이션), 캡처 가져오기 소스 UI, 대화 라이브러리(검색·전체·Markdown 내보내기), 워크플로 실행 이력/리플레이, 내보내기·중지 결함 수정, 검토 일괄 처리, 검색 필터, 원클릭 출처 피드백을 추가했습니다.

상세 내용: [docs/ko/releases/RELEASE_NOTES_v14.5.0.md](./releases/RELEASE_NOTES_v14.5.0.md).

# [v14.4.0 - Measured Retrieval] (2026-11-27)

실제 EmbeddingGemma 2 및 `BAAI/bge-reranker-v2-m3` 가중치로 처음 측정했으며, "최신" 질문이 최신성 정렬로 답변을 잃던 문제, top-k 절단 전 워크스페이스 범위 적용, 워커 시작 시 재랭커 미리 적재, 동시 콜드 요청에서의 임베딩 모델 단일 적재를 고쳤습니다. `pip install "ltcai[rag]"`는 이제 `torchvision`을 설치합니다. 벡터 경로가 비활성인 상태로 측정되었던 v14.3.0 해시 게이트를 다시 측정해 하한선을 올렸고, 3D 살아있는 브레인의 라벨·WebGL 컨텍스트 손실·호버 피킹을 업데이트했습니다.

상세 내용: [docs/ko/releases/RELEASE_NOTES_v14.4.0.md](./releases/RELEASE_NOTES_v14.4.0.md).

# [v14.3.0 - Temporal Synthesis] (2026-11-27)

첫 답변 후 데스크톱 채팅 접힘, `Cmd/Ctrl+K` "오늘의 브리핑" 화면 이동 열기, 2D 기억 그래프 "구버전 표시" 토글, 커맨드 팔레트 키보드 스크롤을 수정했습니다. 채팅 검색에 IDF/BM25F 관련도 랭킹, `as_of` 유효기간 평가 및 연도 파싱, 엄격한 Self-RAG 커버리지 보류, 채팅 경로 CI 래칫 게이트(`R@5 0.9194 → >=0.98`, `MRR 0.6122 → >=0.85`, `nDCG@10 0.6826 → >=0.87`, `temporal_ordering` `R@5 0.600 → >=0.99`, `MRR 0.267 → >=0.79`)를 추가하고, 공유 번들 내보내기·가져오기, 시간 사전 필터, `LIMIT` 이전 범위 필터, 연대기 fail-closed 뷰어 필터, 덮어쓰기 식별자 인덱싱을 강화했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v14.3.0.md](./releases/RELEASE_NOTES_v14.3.0.md).

# [v14.2.0 - Temporal Synthesis] (2026-11-27)

검색을 시간 중심으로 재구성했습니다: 문맥 접두어를 갖춘 토큰·AST·parent-child 청킹, 새 `auto` 임베딩 기본값과 선택적 `rag` extra를 통한 EmbeddingGemma 2, RRF 대체를 갖춘 cross-encoder 재랭킹, `sort_by`·시간 의도 사전 필터·`SUPERSEDES` 처리를 포함한 2단계 시간 랭킹, 채팅의 대화 이력 반영 질의 재작성·MMR·Self-RAG 게이트, 3D 살아있는 Brain 화면·고정 뷰포트 데스크톱 셸·커맨드 팔레트, `ltcai search` CLI, 다중 사용자 대화 노출·업로드/폴더 소유권·공유 번들 가져오기 수정. 실제 EmbeddingGemma 2 및 reranker 모델 로딩은 빌드 환경에서 검증하지 못했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v14.2.0.md](./releases/RELEASE_NOTES_v14.2.0.md).

# [v14.1.2 - Living Synthesis] (2026-11-25)

모든 추적 소스 언어에 저장소 전역 무주석(zero-comments) 표준을 적용했습니다: 필수 셔뱅 및 `/// <reference ... />` 지시문을 제외한 모든 인라인 주석, 블록 주석, 독스트링, JSDoc, 억제 지시문을 제거하고 전역 설정 완화 없이 소스 코드를 직접 수정해 모든 Ruff, mypy, TypeScript, Rust Clippy 검증을 통과했습니다. `npm run check:no-comments` (`scripts/check_no_comments.mjs`)를 `npm run lint`와 `.github/workflows/ci.yml`에 연동하고 `AGENTS.md`, `CONTRIBUTING.md` 및 한국어 미러에 영구 정책을 명시했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v14.1.2.md](./releases/RELEASE_NOTES_v14.1.2.md).

# [v14.1.1 - Living Synthesis] (2026-11-25)

Python 포매팅, McCabe 복잡도 전역 강제, 서버 i18n 래칫, 컨테이너 위생에 대한 제로 기술 부채 패스를 완료했습니다: 전체 Python 파일 219개를 전용 커밋(`55ba57c381a433066fd94434c3a6250c4a1beb59`)으로 `ruff format .` 포매팅하고 `.git-blame-ignore-revs`에 기록하며 `npm run lint:python` 및 CI에 `ruff format --check .`를 강제했습니다. `create_models_router`와 `create_worker_compute_router`를 분해해 `pyproject.toml`의 `"C901"` 예외를 전량 제거(`max-complexity = 20` 예외 0건)하고 `/worker/extract` 테스트를 `tests/unit/test_worker_compute_extract.py`로 분리했으며, `worker_compute_render.py`와 `worker_resilience.py`를 `NON_ROUTER_HELPERS`에 명시 등록해 `scripts/check_server_i18n.mjs`를 `0 unclaimed` fail-closed 래칫으로 잠갔고, `Dockerfile`의 `lattice-host` 바이너리 복사에 `--chown=lattice:lattice --chmod=0755`를 명시했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v14.1.1.md](./releases/RELEASE_NOTES_v14.1.1.md).

# [v14.1.0 - Living Synthesis] (2026-11-25)

v14.0.0 치명적 회귀 2건을 수정하고 풀스택 정적 분석·문서 최신화를 완료했습니다: Rust ↔ Python 타임스탬프를 오프셋 없는 UTC(`YYYY-MM-DDTHH:MM:SS`)로 통일하고 다중 타임존 회귀 테스트를 추가했으며, Tauri 프로덕션 빌드를 `PortPolicy::PinnedProduction`으로 포트 `4825`에 고정해 충돌 시 즉시 실패(fail-fast)하도록 수정했습니다. Python 전역의 포괄적 `except Exception`을 구체적 예외로 좁히고 Ruff `"BLE"`·McCabe 복잡도 `<= 20`·최소 Bandit 예외를 적용했으며, `rust/lattice-auth`에 `messages.rs`와 `CsrfReason` 열거형을 도입하고 비실패 Tauri 커맨드가 `BackendStatus`를 직접 반환하도록 정리했습니다. 프론트엔드에 TypeScript 7 `"noUncheckedIndexedAccess": true`를 활성화해 68개 파일의 457건 오류를 해소(113개 테스트 파일 / 1,852개 테스트, Vitest 100%)했고, Playwright `visual` 스모크 잡을 PR에서도 실행되도록 확장했으며, 모든 영문·한국어 문서를 `v14.1.0` 기준으로 갱신했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v14.1.0.md](./releases/RELEASE_NOTES_v14.1.0.md).

# [v14.0.0 - Living Synthesis] (2026-11-25)

풀스택 보안·동시성·데스크톱/확장·CI/CD 고도화를 완료했습니다: `lattice-auth` 버전화 `$scrypt$` `Result` 기반 해싱, 상한 레이트 리미터 및 통합 `429` + `Retry-After` 응답과 영문 CSRF 거부; `lattice-core` 순수 Rust UTC 시계(`unsafe` `libc` 제거); `lattice-ingest`/`lattice-chat` 논블로킹 `spawn_blocking` I/O, 상한 HNSW/클라우드 예산 캐시, fail-closed 프록시 클라이언트, `EnvOverlayProbe`; Python 플랫폼 가드 MLX extra, `ContextVar` DI, Ruff 보안 규칙 복원; 엄격 TypeScript 7 플래그 및 `AppRouteView.tsx`(Vitest 100%); 직렬화 Tauri 게이트웨이 생명주기 및 `127.0.0.1:4825` 고정 CSP/권한; VS Code·브라우저 확장 강화; 실제 `windows-latest` Rust CI, `macos-latest` Tauri CI, 다이제스트 고정 멀티스테이지 Docker 스모크 CI; `14.0.0` 아키텍처 문서 최신화를 포함합니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v14.0.0.md](./releases/RELEASE_NOTES_v14.0.0.md).

# [v13.9.0 - Living Synthesis] (2026-11-24)

PR #69 보안·무결성 지적 6건을 모두 해결하고, 16개 디지털 브레인 확장 엔드포인트를 정본 `brain_api::MOUNTED`와 `memory_brain.json`에 통합하며 5개 대화형 React 브레인 거버넌스 패널과 `.github/workflows/nightly-rag-eval.yml`을 추가했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.9.0.md](./releases/RELEASE_NOTES_v13.9.0.md).

# [v13.8.0 - Living Synthesis] (2026-11-24)

디지털 브레인 플랫폼 통합 고도화 로드맵(P0–P3)을 완수했습니다: 결정론적 픽스처와 실제 로컬/클라우드 모델 평가를 분리하고 320개 질의 버전 데이터셋(`datasets/rag_eval_v1.json`)을 추가한 진정성 있는 RAG 평가, 자동 백업·드라이런·장애 주입 테스트를 갖춘 지식 그래프 무결성 검사/복구, 동음이의어 차단·퍼지 점수·선택적 롤백 엔티티 해석, OS 수준 `O_NOFOLLOW` FD 샌드박스 및 클라우드 이그레스 PII/비밀 마스킹, 섀도우 재색인·컷오버·롤백 임베딩 모델 레지스트리, 최소 권한 5역할 멀티에이전트 협업, 지식 학습 루프, OS 감시 파일 이동·일시중지, 모델 출처 계층 UX, 데스크톱 워치독 및 마스킹 `/host/diagnostics`, 토픽 클러스터/지식 공백/비디오 모달리티/감사 보존 정책/오프보딩 취소 영수증을 모두 반영했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.8.0.md](./releases/RELEASE_NOTES_v13.8.0.md).

# [v13.7.2 - Living Synthesis] (2026-11-24)

Rust 워크스페이스 전체의 임포트를 정본 도메인 모듈 경로(`lattice_platform::<domain>::*`, `lattice_agent::<group>::*`)로 전면 이전하고, `lattice-agent`·`lattice-platform`의 구형 평탄 호환성 `pub use` 맵과 마지막 미사용 `lattice_chat::crate_ready()` 스텁을 제거했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.7.2.md](./releases/RELEASE_NOTES_v13.7.2.md).

# [v13.7.1 - Living Synthesis] (2026-11-24)

`lattice-ingest`, `lattice-platform`, `lattice-retrieval`의 잔여 레거시 `forward()` 폴백과 미사용 호환 스텁을 모두 제거하고(`GraphWriter` 미연결 시 일관된 HTTP `503`), `local_files_replay.rs`에 `git init` 기반 `source: "git"` 및 503 통합 테스트를 추가했으며, 모든 벤치마크 문서를 보존한 채 `13.7.0` 이전 리뷰·계획·레거시 문서를 정리했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.7.1.md](./releases/RELEASE_NOTES_v13.7.1.md).

# [v13.7.0 - Living Synthesis] (2026-11-24)

`lattice-ingest`에 단일 라이터 `GraphWriter` 기반 네이티브 Rust Obsidian 볼트(`[[wikilink]]` `LINKS_TO` 엣지) 및 Notion/Git/Mail 연동 브릿지를 구현하고, Vite 8 / Vitest 5 설정을 네이티브 ESM `.mts`로 전환했으며, `v13.0.0` 미만 릴리스 노트를 정리하고 `ARCHITECTURE.md` / `docs/ko/ARCHITECTURE.md`를 `13.7.0` 기준으로 최신화했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.7.0.md](./releases/RELEASE_NOTES_v13.7.0.md).

# [v13.6.0 - Living Synthesis] (2026-11-24)

무의존성 네이티브 TypeScript 7 (`tsgo`) OpenAPI 타입 생성기(`scripts/generate_openapi_types.mjs`)를 도입해 남아 있던 TypeScript 5 의존성(`openapi-typescript@7.13.0`, `openapi-ts5`, `scripts/run_openapi_typescript.mjs`, `overrides`)을 완전히 제거하고, 5개의 대형 `tests/unit/test_cov_p1b_remaining*.py` 커버리지 묶음 파일을 `tests/unit/_runtime_test_fakes.py`와 9개의 도메인별 소형 단위 테스트 모듈로 분할했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.6.0.md](./releases/RELEASE_NOTES_v13.6.0.md).

# [v13.5.0 - Living Synthesis] (2026-11-24)

macOS(`omlx` Homebrew 및 무-Homebrew universal2 휠 폴백, `local_mlx`), Windows(`winget` Ollama / llama.cpp / LM Studio 및 `pip` 폴백), Linux(Ollama 설치 스크립트 및 `pip` / `vllm`) 전 환경 원클릭 **Qwen3.8 27B 4-bit** 설치·다운로드·실행과 실시간 가용 메모리 압박 자동 튜닝을 통합하고, 워크스페이스 타입체커를 **TypeScript 7.0.2 (`tsgo`)**로, `scripts/check_i18n_literals.mjs`를 `@babel/parser`로 전환했으며, `engine_adapters.py` 및 `model_loading.py` 모듈 리팩토링과 데드코드·불필요 테스트 정리를 완료했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.5.0.md](./releases/RELEASE_NOTES_v13.5.0.md).

# [v13.4.2 - Living Synthesis] (2026-11-24)

계층형 RAM/SSD KV 캐시를 지원하는 **oMLX (`jundot/omlx`)** 엔진을 통합하고, **`mlx-community/Qwen3.8-27B-4bit`** 모델을 32GB+ Apple Silicon Mac의 추천 및 다운로드 가능 카탈로그에 등록했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.4.2.md](./releases/RELEASE_NOTES_v13.4.2.md).

# [v13.4.1 - Living Synthesis] (2026-11-23)

프론트엔드(`typescript@7.0.2`, `vitest@5.1.1`, `jsdom@31`, `@testing-library/jest-dom@8`), Rust 워크스페이스(`axum@0.8`, `rusqlite@0.43`, `sha2@0.11`, `scrypt@0.12`, `fancy-regex@0.20`, `zip@9`, `reqwest@0.13`, `ed25519-dalek@3`, `notify@8`), Tauri 데스크톱(`tauri@2.11.6`, `plist@1.8.0`, `time@0.3.55`)의 메이저/브레이킹 의존성 업그레이드 호환성을 해결하고 Vitest 100% 커버리지 및 전체 워크스페이스 빌드를 복구했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.4.1.md](./releases/RELEASE_NOTES_v13.4.1.md).

# [v13.4.0 - Living Synthesis] (2026-11-20)

모델별 코드 분기 없는 범용 적응형 에이전트 하네스(`probe.rs` 3턴 마이크로 프로브, 관찰 우선 도구 순위화·한/영 도메인 분류, 결정론적 UI 바운딩 박스 중앙 좌표 해석 `ui_resolve.rs`, JSON 구문 복구·ChatML 프리필, 활성/폐기 증거 분리 `rag_grounding.rs`), 모듈화된 네이티브 웹 하네스·컴퓨터 유즈 브리지 정합성, 로컬 `Qwen2.5-0.5B-Instruct-Q4_K_M` 대상 25개 태스크 실측 통과율을 `28.0%`(Raw) / `24.0%`(Standard) → `84.0%`(`+56.0 pp` / 상대 `+200.0%`, 컴퓨터 유즈 `100.0%`, RAG 그라운딩 `100.0%`, 지연 시간 `-63.3%`)로 향상시킨 실증 벤치마크, 그리고 100% 한/영 양방향 GitHub 마크다운 대등성을 적용했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.4.0.md](./releases/RELEASE_NOTES_v13.4.0.md) · 벤치마크 보고서: [docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md](./ADAPTIVE_HARNESS_BENCHMARK.md).

# [v13.3.1 - Living Synthesis] (2026-11-19)

시맨틱 임베딩 계약용 2단계 비동기 증분 청크 동기화(`plan_incremental_sync` + 비동기 `/worker/embed` + `commit_incremental_sync`, `watch_deliver.rs`), `AnswerProof.tsx` 주장 검증 텔레메트리(`claim_verification`) 및 `BrainIntelligencePanel.tsx` 개체 통합·시간축 요약 카드(한/영 i18n · Vitest 100%), 전 스택 주간 `.github/dependabot.yml` 자동 감시를 적용했습니다.

상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v13.3.1.md](./releases/RELEASE_NOTES_v13.3.1.md).

# [v13.3.0 - Living Synthesis] (2026-11-19)

v13.2.0 핵심 서브시스템(`post_idempotent_compute`, `verify_grounding_and_abstention`, `entity_resolution`·`temporal`, `DebouncedWatchEngine`·`sync_document_incremental`, `DurableWorkflowStore`)을 실제 HTTP·채팅·감시·워크플로 경로에 전면 연결하고, `worker_resilience.py` 동시성/취소/스트리밍 타임아웃 버그 및 `ingest.rs` 임시 파일 충돌·오버레이 오류 침묵을 수정했으며, Rust 비테스트 `.unwrap()` 0건 달성, 중복 `unsafe libc` 시간 블록 7개 단일화(`clock.rs`), 전 스택 800줄 초과 프로덕션 파일 0건 달성(Vitest 100% 유지)을 완료했습니다.

상세 릴리스 노트: [docs/releases/RELEASE_NOTES_v13.3.0.md](../releases/RELEASE_NOTES_v13.3.0.md).

# [v13.2.1 - Living Synthesis] (2026-11-19)

Rust 전 워크스페이스(`lattice-auth`, `lattice-core`, `lattice-ingest`, `lattice-retrieval`, `lattice-agent`, `lattice-platform`, `lattice-host`)와 Python(`model_capability_registry.py`, `worker_compute.py`), Frontend(`brainData.ts`) 대형 모듈 분할 리팩터링, 전 스택 미참조 데드 코드 및 구형 오비탈 Brain 레이어 제거(Vitest 100% 유지), Ubuntu `t64` 시각 회귀 CI 미러 페일오버 하드닝을 적용했습니다.

상세 릴리스 노트: [docs/releases/RELEASE_NOTES_v13.2.1.md](../releases/RELEASE_NOTES_v13.2.1.md).

# [v13.2.0 - Living Synthesis] (2026-11-19)

이중 시간축(Bi-temporal) 지식 그래프·시점 조회 및 비파괴 한/영 개체 통합(`temporal.rs`, `entity_resolution.rs`), 주장 단위 근거 검증·기권(`grounding.rs`) 및 검색/생성 분리형 모델 무관 RAG 평가(`rag_eval_grounded.rs`), OS 이벤트 디바운스 감시·청크 단위 증분 재임베딩·표/페이지/OCR 구조 보존 수집(`incremental_watch.rs`, `incremental_sync.rs`, `document_structure.rs`), 원자적 체크포인트·멱등 원장·재시작 승인 복구·롤백을 갖춘 내구성 DAG 에이전트 워크플로 엔진(`kernel/workflow.rs`), 워커 멱등 재시도·타임아웃 격리(`worker.rs`, `worker_resilience.py`)·클라우드 비밀 파일 차단(`boundary.rs`)·정직한 그래프 상태 프로브(`onedoor.rs`, `audit.rs`) 및 Section 16 종단간 제품 검증 스위트(`roadmap_section16_suite.rs`, 16.1–16.4)를 적용했습니다.

상세 릴리스 노트: [docs/releases/RELEASE_NOTES_v13.2.0.md](../releases/RELEASE_NOTES_v13.2.0.md).

# [v13.1.0 - Living Synthesis] (2026-11-18)

지식 그래프 인터랙티브 노드 인스펙터·단일 조회 2-Hop 이웃 추론 합성(`neighborhood_synthesis.rs`, `GraphNodeInspector.tsx`, `MultiHopSynthesisView.tsx`)·상충 필터 및 원클릭 상충 기억 제안/해결(`ContradictionInspector.tsx`), 채팅 답변 원클릭 **Brain에 기억하기** 승격·인라인 변경 제안 diff 승인/거절(`InlineStagedProposals.tsx`)·실시간 도구 단계 표시 및 출처 모달 그래프 점프(`AnswerProof.tsx`), 임베딩 진행률 바·즉시 인덱싱 드레인(`POST /api/index/drain`)·`stale_embedder` 보존(`health.rs`), 모델 다운로드 바이트/파일 표시 및 협력적 취소(`InstallScreen.tsx`, `ModelsPanel.tsx`), `⌘K` 지식 노드 포커스·작업공간 즉시 쿼리 무효화 및 한/영 무누수 로컬라이제이션(Vitest 100%)을 적용했습니다.

상세 릴리스 노트: [docs/releases/RELEASE_NOTES_v13.1.0.md](../releases/RELEASE_NOTES_v13.1.0.md).

# [v13.0.0 - Sovereign Synthesis] (2026-11-18)

크로스 도메인 결합 제거(`lattice_core::redact`, `lattice_agent::seam::worker`, `modelops`→`http_reply`, `domain_boundaries.rs`)와 통합 Rust 서버 i18n(`lattice-auth`→`lattice_core::messages`, `check_server_i18n.mjs` 146개 카탈로그 검증), 다단계(2-Hop) 지식 그래프 추론 체인·매개 개념·상충 감지 합성(`reasoning_paths.rs`, `MultiHopSynthesisView.tsx`), 단일 트랜잭션 리뷰 스토어·폴더 재구성 원클릭 되돌리기(`reversible_reorganization.rs`, `ReviewCard.tsx`) 및 대화 문서 세션 영속화(`chat_document_sessions.json`), 프론트엔드 API 모듈 분할(`streaming.ts`, `transfers.ts`, Vitest 100%) 및 Tauri 백엔드 모듈화를 적용했습니다.

상세 릴리스 노트: [docs/releases/RELEASE_NOTES_v13.0.0.md](../releases/RELEASE_NOTES_v13.0.0.md).

---

# 릴리스 노트 색인

이 저장소는 **13.0.0부터 16.2.0까지**의 공개 릴리스 이력을 유지합니다(최신 Rust 호스트 + 도메인 그룹 아키텍처 세대). `SECURITY.md`가 `16.x`, `15.x`, `14.x` 및 `13.x` 세대를 지원하며, 이 색인 역시 동일한 경계를 따릅니다.

## 릴리스 목록 (13.0.0+)

- [v16.2.0 - Trusted Local Workspace](releases/RELEASE_NOTES_v16.2.0.md)
- [v16.1.3 - Trusted Local Workspace](releases/RELEASE_NOTES_v16.1.3.md)
- [v16.1.2 - Trusted Local Workspace](releases/RELEASE_NOTES_v16.1.2.md)
- [v16.1.1 - Trusted Local Workspace](./releases/RELEASE_NOTES_v16.1.1.md)
- [v16.1.0 - Trusted Local Workspace](./releases/RELEASE_NOTES_v16.1.0.md)
- [v16.0.0 - Spatial Intelligence Studio](./releases/RELEASE_NOTES_v16.0.0.md)
- [v15.9.0 - Lean 28-Crate Core & Native Engine](./releases/RELEASE_NOTES_v15.9.0.md)
- [v15.8.0 - Verified Runtime & Studio](./releases/RELEASE_NOTES_v15.8.0.md)
- [v15.7.0 - Verified Runtime & Studio](./releases/RELEASE_NOTES_v15.7.0.md)
- [v15.6.0 - Complete Local Studio](./releases/RELEASE_NOTES_v15.6.0.md)
- [v15.5.0 - Peak Local Engine](./releases/RELEASE_NOTES_v15.5.0.md)
- [v15.4.0 - Teach by Example](./releases/RELEASE_NOTES_v15.4.0.md)
- [v15.3.1 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.3.1.md)
- [v15.3.0 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.3.0.md)
- [v15.2.1 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.2.1.md)
- [v15.2.0 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.2.0.md)
- [v15.1.0 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.1.0.md)
- [v15.0.2 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.0.2.md)
- [v15.0.1 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.0.1.md)
- [v15.0.0 - Native Runtime, Living Studio](./releases/RELEASE_NOTES_v15.0.0.md)
- [v14.9.0 - Native Paths, Inspectable Runs](./releases/RELEASE_NOTES_v14.9.0.md)
- [v14.8.0 - Safe Restore, Reliable Runs](./releases/RELEASE_NOTES_v14.8.0.md)
- [v14.7.0 - Private Scope, Verified Index](./releases/RELEASE_NOTES_v14.7.0.md)
- [v14.6.0 - Within Your Scope](./releases/RELEASE_NOTES_v14.6.0.md)
- [v14.5.0 - Living Automations](./releases/RELEASE_NOTES_v14.5.0.md)

- [v14.4.0 - Measured Retrieval](./releases/RELEASE_NOTES_v14.4.0.md)
- [v14.3.0 - Temporal Synthesis](./releases/RELEASE_NOTES_v14.3.0.md)
- [v14.2.0 - Temporal Synthesis](./releases/RELEASE_NOTES_v14.2.0.md)
- [v14.1.2 - Living Synthesis](./releases/RELEASE_NOTES_v14.1.2.md)
- [v14.1.1 - Living Synthesis](./releases/RELEASE_NOTES_v14.1.1.md)
- [v14.1.0 - Living Synthesis](./releases/RELEASE_NOTES_v14.1.0.md)
- [v14.0.0 - Living Synthesis](./releases/RELEASE_NOTES_v14.0.0.md)
- [v13.9.0 - Living Synthesis](./releases/RELEASE_NOTES_v13.9.0.md)
- [v13.8.0 - Living Synthesis](./releases/RELEASE_NOTES_v13.8.0.md)
- [v13.7.2 - Living Synthesis](./releases/RELEASE_NOTES_v13.7.2.md)
- [v13.7.1 - Living Synthesis](./releases/RELEASE_NOTES_v13.7.1.md)
- [v13.7.0 - Living Synthesis](./releases/RELEASE_NOTES_v13.7.0.md)
- [v13.6.0 - Living Synthesis](./releases/RELEASE_NOTES_v13.6.0.md)
- [v13.5.0 - Living Synthesis](./releases/RELEASE_NOTES_v13.5.0.md)
- [v13.4.2 - Living Synthesis](./releases/RELEASE_NOTES_v13.4.2.md)
- [v13.4.1 - Living Synthesis](./releases/RELEASE_NOTES_v13.4.1.md)
- [v13.4.0 - Living Synthesis](./releases/RELEASE_NOTES_v13.4.0.md)
- [v13.3.1 - Living Synthesis](./releases/RELEASE_NOTES_v13.3.1.md)
- [v13.3.0 - Living Synthesis](../releases/RELEASE_NOTES_v13.3.0.md)
- [v13.2.1 - Living Synthesis](../releases/RELEASE_NOTES_v13.2.1.md)
- [v13.2.0 - Living Synthesis](../releases/RELEASE_NOTES_v13.2.0.md)
- [v13.1.0 - Living Synthesis](../releases/RELEASE_NOTES_v13.1.0.md)
- [v13.0.0 - Sovereign Synthesis](../releases/RELEASE_NOTES_v13.0.0.md)

## 정본 이력

버전별 정본 릴리스 이력은 아래 문서에서 관리됩니다.

- [RELEASE.md](./RELEASE.md)
- [docs/CHANGELOG.md](../CHANGELOG.md)
