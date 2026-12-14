[![English](https://img.shields.io/badge/English-English-475569?style=flat-square)](docs/plan.md) [![한국어](https://img.shields.io/badge/한국어-Active-2563eb?style=flat-square)](plan.md)

# Lattice AI 장기 개발 계획

**분석 기준** · 2026-12-12 · v15.6.0 Complete Local Studio · `3e57ab42` · 착수 후 18개월

첫 번째 릴리스의 목표는 **사용자가 설치한 프로그램과 에이전트가 내린 결론을 모두 검증할 수 있게 하는 것**이다. 지금은 npm 설치기가 기대하는 파일과 배포 작업이 만드는 파일이 다르고, 다중 에이전트의 검증 역할은 내용이 있는 응답을 받기만 해도 검증 성공을 반환할 수 있다. 두 문제부터 해결한다.

이후에는 한국어 문서 한 건을 가져와 출처를 확인하고, 규칙을 가르치고, 계산 결과를 검토한 뒤 다시 복원하는 과정을 하나의 제품 시나리오로 관리한다. 일정과 목표치는 제안이다. 아래의 실측값, 소스에서 확인한 동작, 앞으로 구현할 일을 구분한다. 원격 저장소의 비밀값 설정, 실제 배포 파일의 서명 여부, 유료 API 동작은 소스만으로 판정하지 않는다.

## 1. 실행 순서와 출시 조건

한 팀이 동시에 두 작업까지 맡는다고 가정한다. 담당은 직무 기준이다. 한 명이 진행한다면 표의 위에서부터 처리하되 인증서 신청과 평가 장비 확보는 첫 주에 시작한다. 일정이 밀리면 마지막 두 단계의 범위를 줄인다. 권한 검사와 복구 검증은 유지한다.

| 단계 | 기간 | 주 담당 | 선행 조건과 산출물 | 다음 단계로 넘어가는 기준 |
|---|---|---|---|---|
| M0 신뢰성 | 1~4주 | 릴리스·런타임 | 아래 PR 1~6으로 배포 증명, 설치, 실행 권한, 검증 결과, 비밀 저장을 고친다 | 다른 트리의 릴리스와 근거 없는 성공을 거부한다. 깨끗한 환경에서 지원 대상별로 실행한다 |
| M1 실행 구조 | 2~3개월 | 에이전트·플랫폼 | M0의 회귀 테스트 위에서 실행 컨텍스트, 도구 목록, 설정 소유권을 정리한다 | 모든 제품 경로에서 동일한 정책과 취소 결과를 재현한다. 서명 검증을 통과한 대상만 정식 배포한다 |
| M2 데이터 품질 | 4~6개월 | 수집·검색 | M1의 사용자 범위와 실행 식별자를 수집, 검색, 평가에 연결한다 | 한국어 장문 재수집, 검색 품질, 비공개 격리, 중단 후 복원을 모두 검증한다 |
| M3 작업 경험 | 7~9개월 | Studio·데스크톱 | M2의 근거 위치와 실패 사유를 화면과 확장에 노출한다 | 새 사용자와 복귀 사용자가 같은 예제 작업을 키보드만으로 완료한다 |
| M4 성능·운영 | 10~12개월 | 추론·품질 | M2·M3에서 고정한 업무로 하드웨어별 용량과 대기 시간을 비교한다 | 메모리 압박과 취소를 반복해도 다음 작업이 가능하며 품질 기준을 유지한다 |
| M5 선택적 확장 | 13~18개월 | 플랫폼·제품 | 실제 조직 사용량과 지원 요청으로 실험 하나를 선택한다 | 도입 비용, 복구 시간, 성능을 비교해 기본값 유지 또는 선택 기능 승격을 결정한다 |

**출시 판단** · 설치 파일 출처가 불명확하거나, 다른 사용자의 자료가 노출되거나, 미승인 변경이 적용되거나, 복원이 실패하면 해당 후보의 배포를 멈춘다. 이전에 검증한 버전과 백업을 보존한다. 외부 인증서나 모델이 없으면 해당 항목을 ‘미검증’으로 표시하고 독립적인 개발과 로컬 검증은 계속한다.

## 2. 저장소에서 확인한 출발점

### 문서와 최근 변경을 읽는 순서

- [아키텍처](ARCHITECTURE.md)와 [기능 현황](FEATURE_STATUS.md)은 15.6.0 기준이다. [기존 로드맵](docs/ROADMAP.md)은 2026-11-29의 15.0.0 기록이다. 거기에 기록된 워커 16개 경로, 고정 포트, PDF 위임 설명은 당시 맥락으로만 읽는다. 현재 워커 허용 목록은 6개이고 PDF 처리는 Rust가 소유하며 데스크톱은 제한된 포트 범위를 쓴다.
- `17526afd`에서 샌드박스 격리와 엔진 로드 취소를 강화했다. `b551c24b`에서 가르친 작업, 가정 분석, 모델 간 인계와 백업 범위를 늘렸다. `367f6a36`에서 로컬 추론과 캐시를 개선했다. [변경 이력](docs/CHANGELOG.md)의 하드웨어별 성능 수치는 재현 비교에만 쓴다.
- `4fc93e3d`에서 야간 평가 대상을 `lattice-retrieval-eval`로 고쳤고 `5605247b`에서 사이드카 E2E 경로 필터를 작업 안으로 옮겼다. 필수 검사 결과를 항상 보내는 구조는 유지한다.
- `3e57ab42`는 직전 커밋 대비 211개 파일을 바꿨다. 정적 번들도 포함한 수치다. HWP/HWPX, 장문 파싱, 클라우드 키 관리, 규칙 작성과 가정 분석 UI, 다중 에이전트 실시간 호출, 신경망 평가 함수, 설치기와 포트 대체 동작이 들어왔다. 이 기능들을 다시 만드는 대신 실패·취소·복구 경로를 연결한다.
- `frontend/openapi.json`에서 경로 484개와 HTTP 작업 532개를 집계했다. API 추가 시 실제 라우터, `rust/fixtures/openapi/`, `scripts/openapi_route_families.json`, `frontend/openapi.json`, `frontend/src/api/openapi.ts`를 함께 확인한다. 이 수치는 명세 규모이며 실제 요청 성공률은 별도로 측정한다.

### Rust 워크스페이스 52개 구성원

`rust/Cargo.toml`의 구성원은 `lattice-*` 51개와 개발 도구 `lattice-xtask`다. 표의 이름은 모두 `rust/` 바로 아래 디렉터리다. `src-tauri/Cargo.toml`은 별도 빌드이고 `rust/fuzz`는 워크스페이스에서 제외된다. `cargo metadata --locked --no-deps --format-version 1` 기준 내부 일반 의존성은 279건이다. 개발·빌드 전용 의존성은 제외했다.

| 책임 | 구성원 | 변경 방향 |
|---|---|---|
| 진입점과 수명 주기 | `lattice-host`, `lattice-gateway-core`, `lattice-supervisor` | 호스트는 조립, 게이트웨이는 HTTP 변환, 감독자는 프로세스 생명주기를 맡는다 |
| 공통 기반 | `lattice-base`, `lattice-store`, `lattice-inference`, `lattice-content`, `lattice-code-grammar` | 공통 타입·저장·전송·쓰기 정제·문법 처리를 분리하고 제품 정책이 아래 계층으로 퍼지는 것을 막는다 |
| 신원과 정책 | `lattice-auth`, `lattice-audit`, `lattice-governance-core` | 검증한 신원, 결정 사유, 감사 이벤트를 같은 실행 ID로 연결한다 |
| 수집과 그래프 | `lattice-ingest`, `lattice-ingest-core`, `lattice-extract`, `lattice-core`, `lattice-graph-integrity`, `lattice-jobs` | 요청 권한, 파싱, 개념 추출, 단일 쓰기, 정합성 검사, 지연 작업을 단계별로 검증한다 |
| 검색과 지식 API | `lattice-retrieval`, `lattice-retrieval-engine`, `lattice-retrieval-state`, `lattice-api-brain`, `lattice-api-memory`, `lattice-retrieval-eval`, `lattice-hnsw` | HTTP와 검색 알고리즘을 분리하고 제품의 검색 경로로 품질을 측정한다 |
| 대화와 산출물 | `lattice-chat`, `lattice-chat-core`, `lattice-render` | 대화 흐름, 전송 계약, 문서 생성 사이에 출처와 계산 근거를 유지한다 |
| 에이전트와 하네스 | `lattice-agent`, `lattice-agent-parse`, `lattice-harness-api`, `lattice-harness`, `lattice-harness-support` | 실행 판단과 파싱을 분리하고 공통 계약에 맞춰 도구를 주입한다 |
| 모델과 자원 | `lattice-backends`, `lattice-model-manifest`, `lattice-engine`, `lattice-engine-sys`, `lattice-resource`, `lattice-sys` | 모델 검증, 네이티브 엔진과 FFI, 메모리 한도, 장비 측정을 각 경계에서 테스트한다 |
| 하네스 구현 | `lattice-rag`, `lattice-memory`, `lattice-sandbox`, `lattice-computer`, `lattice-ipc`, `lattice-ipc-proto` | ONNX, 기억 검토, 격리, 기기 조작, 역할 통신과 메시지 규격을 독립 검증한다 |
| 제품 표면 | `lattice-platform`, `lattice-platform-tools`, `lattice-platform-core`, `lattice-platform-knowledge`, `lattice-platform-state` | 제안·워크플로, 도구·MCP, 관리자·셸, 공유·백업, 멤버십·검토 저장소의 소유권을 지킨다 |
| 개발과 측정 | `lattice-bench`, `lattice-perf`, `lattice-xtask` | 재현 가능한 입력, 성능 회귀, 계층과 버전 검사를 자동화한다 |

`cargo xtask layers` 실측에서 경고는 0건이었다. 소스 줄 수로 가중한 최장 경로는 `lattice-base → lattice-store → lattice-inference → lattice-core → lattice-retrieval-engine → lattice-chat → lattice-host`로 310,443줄 중 70,320줄(22.7%)이다. 빌드 시간은 별도로 측정해야 한다. 호스트의 내부 직접 의존성 39개는 조립 역할에 맞는다. 반면 35개 구성원이 의존하는 `lattice-base`에는 특정 화면이나 공급자 설정을 추가하지 않는다.

## 3. M0 · 첫 한 달의 병합 순서

각 항목을 독립 PR로 만든다. PR 1~2는 배포 담당, PR 3~5는 런타임 담당이 병행한다. PR 6은 두 경로에서 발견한 차이를 CI에 고정한다. 변경 전 실패하는 회귀 테스트를 먼저 제출하고 같은 PR에서 고친다.

### PR 1 · 배포할 커밋과 검사한 소스가 같은지 증명한다

[배포 지침](RELEASE.md)은 트리 일치를 요구한다. `scripts/verify_release_ci.mjs`는 대상 SHA 또는 연결된 PR의 head SHA에서 성공한 실행을 찾지만 트리를 비교하지 않으며 전달된 `--allow-manual`도 해석하지 않는다. `.github/workflows/release.yml`과 `.github/workflows/publish.yml`이 이 스크립트를 공유한다.

1. GitHub 응답 조회와 판정 함수를 분리한다. 저장소, 워크플로 ID, 이벤트, 대상 브랜치, 병합된 PR과 대상 커밋의 관계, 최신 시도 및 필수 작업 전체의 성공을 검증한다. PR의 실제 테스트 체크아웃에서 트리 SHA를 기록하고 신뢰할 수 있는 실행 ID와 연결한다. PR head와 임시 병합 커밋을 구분한다.
2. 병합 결과의 트리와 검사한 트리가 다르거나 증거가 없으면 중단한다. 수동 예외는 플래그가 있고 정확한 main 대상 SHA에서 전체 CI를 수동 실행한 경우에만 인정한다. 태그 생성 직전과 CD 시작 시 같은 판정을 반복한다. 태그가 이미 있으면 가리키는 커밋도 비교한다.
3. 새로 만들 `tests/verify-release-ci.test.cjs`에 동일 트리의 squash 병합, 다른 트리, 다른 PR, 일부 작업 생략, 실패 후 재실행, 수동 허용·거부, 증거 조회 실패를 넣는다. CI에서는 저장소 환경값 누락을 로컬 성공으로 처리하지 않는다. 증명 로직이 실패하면 배포만 정지한다.

### PR 2 · 깨끗한 컴퓨터에서 CLI 설치를 검증한다

`scripts/postinstall.mjs`의 `resolveReleaseAsset`은 `darwin-arm64`, `darwin-x64`, `linux-x64`, `linux-arm64`, `win32-x64`를 지원 대상으로 나열한다. 릴리스 작업은 wheel, sdist, tgz, VSIX, DMG, NSIS, MSI를 모은다. 이 흐름에서 독립 실행 파일 `lattice-host-<대상>`과 Windows용 `.exe`, 각 `.sha256`의 생성 단계를 찾을 수 없다. 소스 체크아웃과 일반 CI에서는 설치기 다운로드 자체를 건너뛴다.

- 지원 대상 목록을 한 곳에서 읽어 빌드 행렬과 설치기를 생성한다. 각 대상에서 빌드·실행을 검증해 통과한 파일만 목록에 싣는다. `scripts/stage_release_assets.mjs`와 `scripts/validate_release_artifacts.mjs`에서 버전, 대상, 크기, 해시, 서명된 목록과 실제 파일의 일치를 검사한다. 같은 서버에서 받은 체크섬 외에 신뢰할 서명 키를 설치기에 고정하고 키 교체 절차를 둔다.
- `bin/ltcai.js`와 `tests/ltcai-launcher.test.cjs`에 빈 홈, 이전 버전 캐시, 오프라인, 잘못된 해시, 지원하지 않는 환경을 추가한다. 기존 사용자 지정 실행 파일은 덮어쓰지 않는다. 관리 캐시는 버전과 해시를 재검증한다.
- 배포 전 별도 임시 디렉터리에서 실제 tgz와 테스트용 파일 서버로 설치한다. 해당 하위 프로세스에서만 CI 건너뛰기를 해제한다. 각 지원 대상에서 `lattice-host --version`, 로컬 기동과 종료를 확인한다. 실패한 대상은 지원 표시와 배포 목록에서 함께 보류한다.

### PR 3 · 다중 에이전트 실행의 소유권을 일치시킨다

`rust/lattice-platform-tools/src/toolsurface/agents/multi_agent.rs`의 레지스트리는 최근 실행 64개를 메모리에 관리한다. 목록·상세·중지·이벤트 핸들러는 로그인 확인 뒤 목록 전체 또는 실행 ID로 조회한다. 상위 미들웨어까지 포함한 사용자 간 격리는 통합 시험으로 확인한다.

- `rust/lattice-host/src/gateway/scopes.rs`와 `rust/lattice-platform-state/src/workspace/store.rs`의 권한 판단을 주입한다. 생성 때 검증한 소유자와 작업 공간을 고정하고 이후 모든 조회와 SSE 재연결에서 멤버십을 다시 확인한다. 실행 중 권한이 사라지면 구독을 끝낸다.
- `rust/lattice-host/tests/agent_isolation_e2e.rs`에서 동일 공간의 두 사용자, 외부 공간, 탈퇴한 사용자로 목록·상세·중지·구독을 검증한다. 무권한 응답에 목표나 실행 존재 여부가 드러나지 않아야 한다. 65번째 실행에서도 진행 중인 작업의 중지 수단은 보존한다.

### PR 4 · 모델 응답과 검증 판정을 분리한다

같은 파일의 `build_worker`는 모델 호출 실패나 빈 출력 때 결정론적 응답으로 넘어간다. 검증 역할은 비어 있지 않은 텍스트에 `Verified`를 부여하고 모의 경로도 같은 판정을 생성한다. 최종 상태는 `rust/lattice-agent/src/kernel/multi_agent_runner.rs`가 충돌 상태와 함께 결정한다.

- 역할별로 실제 모델, 사용자가 요청한 모의 실행, 사용 불가, 호출 오류를 구분한다. 외부 입력 `role_outputs`는 테스트 또는 명시적 모의 실행에 한정한다. 모의 결과는 실제 도구 영수증이나 검토 승인을 만들 수 없게 한다.
- 검증기는 주장별 출처, 실제 도구 결과, 충돌 ID별 해결 근거를 검사한다. 근거 누락, 거부 문장, 시간 초과, 검증 불가능은 `NeedsReview`로 전달하고 명시적 반증은 `Rejected`로 보존한다. `rust/lattice-agent/src/kernel/agentloop/verification.rs`의 단일 실행 원칙과 맞춘다.
- 실제 성공·부정 응답·모델 부재·빈 출력·부분 실패·취소를 고정 입력으로 실행한다. 거짓 성공 0건, 기존 `loop` 요약과 역할별 실행 모드 표시를 통과 조건으로 둔다.

### PR 5 · 키 저장 실패와 삭제 실패를 사용자에게 알린다

`rust/lattice-chat/src/cloud/keyref.rs`는 키체인 저장 실패 시 파일에 키를 기록한다. Unix에서는 임시 파일을 쓴 뒤 권한 변경 결과를 무시하고, 삭제 때도 키체인 삭제 오류를 무시한다. `rust/lattice-chat/src/routes.rs`의 POST·DELETE와 `frontend/src/api/cloud.ts`에 비밀값이 없는 저장 위치·정리 상태를 추가한다.

- 키체인을 우선하고 파일 대체는 명시적 선택으로 제공한다. Unix는 생성 시점부터 0600, Windows는 사용자 전용 ACL을 검증한다. 검증 실패 시 저장을 중단한다. 동시 저장을 직렬화하고 새 참조 검증 후 원자적으로 전환한다. 이전 키 정리 실패를 재시도할 수 있게 한다.
- 공급자나 목적지 변경 때 이전 키를 자동 승계하지 않는다. `rust/lattice-chat-core/src/cloud/provider.rs`와 함께 원격 HTTPS, 명시적인 로컬 예외, 리디렉션과 전송 정책을 검증한다. `local_only` 요청은 설정과 무관하게 외부 호출 0건이어야 한다. 로그, 오류, 백업, 브라우저 캐시에는 테스트 키가 없어야 한다.

### PR 6 · 테스트 대상 누락을 자동으로 찾는다

`.github/workflows/ci.yml`의 Linux `rust-core`와 `rust-runtime`에서 명시적으로 선택한 nextest 패키지는 합쳐서 38개다. Windows는 전체 워크스페이스를 실행한다. Linux 두 목록에서 빠진 14개는 `lattice-audit`, `lattice-bench`, `lattice-computer`, `lattice-content`, `lattice-engine`, `lattice-engine-sys`, `lattice-governance-core`, `lattice-ipc`, `lattice-ipc-proto`, `lattice-memory`, `lattice-rag`, `lattice-render`, `lattice-resource`, `lattice-sys`다.

- Cargo 메타데이터로 분할 목록의 합집합과 중복을 검사한다. Linux 전체 단위 테스트와 문서 테스트의 누락을 막고 OS 전용 기능은 해당 실행기에서 따로 확인한다. `.github/workflows/e2e-sidecar.yml`의 경로 필터에 감독자, 게이트웨이, 추론, MLX 캐시와 허용 목록 변경을 포함한다. 변경 범위를 판별할 수 없으면 실행한다.
- `.github/workflows/auto-merge.yml`과 `.github/workflows/dependabot-auto-merge.yml`의 중복을 정리한다. 더 엄격한 업데이트 종류·패키지·작성자 검사를 한 곳에서 수행한다. 권한이 있는 작업에서 PR 코드를 실행하지 않는다. major 업데이트와 일반 PR은 자동 병합 대상에서 제외하는 테스트를 둔다.

## 4. M1 · 실행 구조와 기술 부채 정리

[에이전트 지도](rust/lattice-agent/ARCHITECTURE.md)와 [플랫폼 지도](rust/lattice-platform/ARCHITECTURE.md)를 기준으로 기존 함수를 작은 단위로 옮긴다. 먼저 같은 입력에 대해 변경 전후의 응답·이벤트·부작용을 비교하는 테스트를 둔다. 공개 API를 바꾸는 PR과 파일 이동 PR을 나눈다.

### 4.1 요청에서 모델 호출까지

1. **실행 컨텍스트** · `rust/lattice-host/src/gateway/agent_bind.rs`와 `rust/lattice-host/src/gateway/harness/run.rs`에서 사용자, 공간, 실행 ID, 기한, 취소 신호를 한 번 확정한다. `rust/lattice-harness-api/src/exec.rs`의 `ExecContext`와 `InferencePort`를 주입한다. 역할마다 새 `WorkerClient::new`를 만드는 부분은 `rust/lattice-agent/src/seam/worker.rs`의 `with_inference`로 연결한다. 기존 `/agent/llm`은 Rust의 호환 경로다. Python 허용 목록에 추가하지 않는다.
2. **에이전트 실행** · `rust/lattice-agent/src/kernel/agentloop/mod.rs`에서 준비·실행·검증에 필요한 의존성만 전달한다. `rust/lattice-agent/src/kernel/trace.rs`의 호출, 복구, 재시도, 도구 결과를 보존한다. `rust/lattice-agent/src/kernel/probe.rs`와 `rust/lattice-agent-parse/src/parse/`의 공통 점수로 standard·compact·guided를 선택한다. 모델명 분기 없이 약한 모델과 잘못된 도구 인수를 회귀 시험한다.
3. **도구 목록** · `rust/lattice-agent/src/tools/catalog.rs`, `rust/lattice-host/src/gateway/agent_catalog.rs`, `rust/lattice-harness-support/src/registry.rs`, `rust/lattice-platform-tools/src/toolsurface/mcp/catalog.rs`에서 이름·인수·효과·승인 요구를 대조한다. `rust/lattice-harness-api/src/tool.rs`의 `ToolDescriptor`를 기준으로 각 표면에 허용한 항목만 투영한다. 같은 이름이면 설치한 스킬이 우선한다. 읽기 전용 도구가 쓰기 권한을 얻지 못하는지 스냅샷으로 고정한다.
4. **설정과 호환 경로** · `rust/lattice-gateway-core/src/settings.rs`에서 환경값을 한 번 읽고 호스트가 불변 설정을 배포한다. `rust/lattice-harness/src/gateway.rs`와 `rust/lattice-chat-core/src/inference.rs`의 스트리밍·일반 호출을 같은 시험으로 비교한다. `/host/metrics`의 `lattice_inference_calls_total`에서 기본 설정의 의도하지 않은 direct 호출이 두 릴리스 연속 0건인지 확인한다. 그 뒤에만 `LATTICEAI_LEGACY_INFERENCE`와 `LATTICEAI_HARNESS=0`의 폐기 일정을 공지한다. 검증 기간에는 기존 전환 방법을 유지한다.

### 4.2 큰 모듈을 나눌 기준

| 기준 시점 파일 | 먼저 옮길 책임 | 그대로 둘 책임과 회귀 검사 |
|---|---|---|
| `rust/lattice-backends/src/runtime/servers.rs` · 986줄 | 실행 파일 탐색과 공급자별 인수 생성 | 프로세스 소유권을 한곳에 유지한다. 마지막 모델 해제 시 직접 시작한 프로세스만 종료한다 |
| `rust/lattice-gateway-core/src/runtime_api.rs` · 968줄 | 모델 준비 SSE, 생성 응답 변환, 네이티브 파싱 핸들러 | 라우터 등록과 인증 순서를 보존한다. 연결 해제, 오류 코드, 마지막 프레임을 대조한다 |
| `rust/lattice-harness/src/orchestrator.rs` · 942줄 | 검색·기억 조립, 이력 압축, 종료 판정 | 단계 전이와 예산 차감은 한곳에 유지한다. 같은 입력의 도구 순서와 취소 결과를 비교한다 |

다음 변경이 필요한 모듈부터 한 책임씩 분리한다. 새 순환 의존성, 교차 크레이트 재수출, 1,000줄 초과 파일을 허용하지 않는다. `rust/lattice-xtask/src/layers.rs`와 `rust/lattice-xtask/src/reexports.rs`로 검사한다. 파일 수를 줄이기 위해 서로 다른 권한 경계를 합치지 않는다.

### 4.3 보안과 서명

- **macOS** · 두 배포 워크플로에 중복된 Apple 설정·서명·공증·검사를 공통 작업으로 옮긴다. 현재 비밀값이 전혀 없으면 ad-hoc 서명으로 진행하며 일부만 있으면 실패한다. 정식 채널은 Developer ID, 타임스탬프, 공증 티켓 부착, 마운트한 앱 검증과 Gatekeeper 평가를 모두 요구한다. `npm run release:validate:signed`와 새 계정의 최초 실행 시험을 남긴다. ad-hoc 파일은 내부 시험용으로 분리한다. 임시 키체인은 실패 시에도 정리한다.
- **Windows** · `.github/workflows/release.yml`의 `windows-installer`에서 내부 실행 파일을 먼저 서명하고 NSIS와 MSI를 만든 뒤 두 설치 파일도 Authenticode로 서명한다. 게시자, 타임스탬프, 신뢰 체인, 설치·업그레이드·제거와 사용자 데이터 보존을 깨끗한 VM에서 확인한다. PowerShell 7.4 미만에서는 네이티브 명령을 단계별로 분리한다. 7.4 이상에서 여러 명령을 실행할 때는 `$ErrorActionPreference = 'Stop'`과 `$PSNativeCommandUseErrorActionPreference = $true`를 먼저 설정한다.
- **공급망** · `.github/workflows/dependency-audit.yml`의 Python·npm CycloneDX에 Rust 두 잠금 파일과 VS Code 확장 의존성을 추가한다. 최종 서명 후 해시를 계산한다. 태그, 트리, 빌드 실행 ID, 파일별 해시와 SBOM을 묶고 CD가 재검증한다. 누락 파일을 다시 빌드할 때도 동일한 서명과 검사를 거친다. 읽기 전용 검증과 태그·게시 권한을 분리한다. 서명 키 만료 30일 전 교체 훈련을 하고 키가 폐기되면 후보 배포를 중단한다.
- **격리** · `rust/lattice-harness/src/sandbox.rs`의 `GovernedSandbox`와 `rust/lattice-harness-api/src/sandbox.rs`에서 파일·네트워크·프로세스 격리 중 하나라도 보장되지 않으면 거부한다. macOS Seatbelt, Linux bubblewrap과 seccomp-bpf, Windows Job Object와 AppContainer 각각에서 거부·시간 초과·출력 제한·정리를 검증한다. Unix 역할 소켓의 상대 자격 확인과 Windows 프로세스 내부 채널의 차이를 유지한다. 역할 통신을 별도 프로세스 격리로 표시하지 않는다.
- **외부 모델** · 유료 `api_key` 시험은 전용 예산을 배정한 뒤 보호된 수동 실행부터 시작한다. 합성 문장 1개, 출력 상한, 재시도 0회, 사용량 기록과 초과 시 중단을 적용한다. 일반 PR은 모의 응답으로 검사한다. 모델 목록 조회와 실제 응답 생성의 성공 여부를 분리해 보고한다.

## 5. M2 · 한국어 자료의 원문부터 복구까지

### 5.1 장문 수집과 근거 보존

`rust/lattice-ingest/src/local_files_api/upload_parse.rs`와 `rust/lattice-ingest/src/local_files_api/enrich.rs`에서 파일 유형과 접근 범위를 확인한 후 파서에 전달한다. `rust/lattice-ingest-core/src/filters.rs`의 감시 한도는 37개 확장자, 파일당 **32,000,000바이트**다. `rust/lattice-ingest-core/src/parse/mod.rs`의 입력 한도 **64 MiB**, 전체 본문 **400만 문자**, 호환 경로 **5만 문자**를 구분해 UI에 표시한다.

1. `rust/lattice-ingest-core/src/parse/hwp.rs`와 `rust/lattice-ingest-core/src/parse/hwpx.rs`에 합성 문서 묶음을 추가한다. 압축 HWP 5.0, 여러 구역, 한글 자모·한자·이모지, 병합 셀, 암호화·손상 문서, 한도 직전·일치·초과를 포함한다. 미지원·오류·부분 추출을 구별하고 `truncated`를 마지막 화면까지 전달한다. 압축 해제 누적량과 최대 메모리를 기록한다.
2. `rust/lattice-ingest-core/src/document_structure.rs`에서 문단·표·행·셀·PDF 쪽·OCR 여부를 근거 위치로 보존한다. OCR 공급자가 없을 때 스캔 쪽은 ‘인식 필요’로 남긴다. `rust/fuzz/fuzz_targets/`의 기존 모델 입력 시험에 문서 파서 대상도 추가한다. 원본 기밀 자료는 저장소에 넣지 않는다.
3. `rust/lattice-ingest-core/src/incremental_watch.rs`, `rust/lattice-ingest-core/src/incremental_sync/`, `rust/lattice-ingest/src/local_files_api/jobs_checkpoint.rs`에서 표 한 셀 변경, 이름 변경, 중단 후 재개를 재현한다. 변경되지 않은 청크의 재임베딩 수와 중복 노드는 0을 목표로 한다. 사라진 파일 정리는 사용자 확인 후에만 적용한다.
4. 모든 영속 변경은 `rust/lattice-core/src/graph_write/`의 단일 `GraphWriter`로 보낸다. `rust/lattice-core/src/viewer_scope.rs`에서 본문과 구조 노드의 공개 범위가 같아야 한다. `rust/lattice-core/src/temporal.rs`와 `rust/lattice-core/src/entity_resolution.rs`에서 유효 시점·기록 시점, 별칭 병합 및 `rollback_entity_consolidation` 전후의 조회 결과를 비교한다.

### 5.2 검색 평가를 두 경로로 운영한다

로컬에서 `.github/workflows/nightly-rag-eval.yml`이 선택하는 테스트를 release 모드로 실행했다. `datasets/rag_eval_v1.json`의 문서 40건, 질의 320건 중 답변 가능 248건을 대상으로 한 **결정론적 해시 임베딩** 결과다. 시간 모드는 `ValidFrom`, 평가 기준 시각은 데이터에 고정된 `2026-11-27T00:00:00`이다. 이 결과로 신경망 모델의 답변 품질을 추정하지 않는다.

| 지표 | 실측 | 제안하는 통과 조건 |
|---|---:|---|
| Recall@5 | 0.985887 | 동일 데이터에서 0.98 이상, 범주별 하락 0.02 이내 |
| MRR / NDCG@10 | 0.885753 / 0.888674 | 각각 0.88 이상 |
| 작업 공간 경계 위반 | 0 / 32 | 0건 유지. 시험 수 감소도 실패로 처리 |
| 대체된 근거 제외율 | 1.000000 | 1.0 유지 |
| 상충 자료 32건 Recall@5 | 0.890625 | 0.93 이상을 개선 목표로 둔다 |
| 모호한 질문 32건 MRR | 0.760417 | 0.80 이상을 개선 목표로 둔다 |

- **PR과 야간 기준선** · `rust/lattice-retrieval-eval/src/rag_eval_chat.rs`로 제품 경로를 측정하고 `rust/lattice-retrieval-eval/src/rag_eval_grounded.rs`에서 검색, 주장별 근거, 답변 보류를 따로 검사한다. 먼저 상충 자료의 누락 문서와 모호한 질의의 첫 정답 순위를 추적한다. `rust/lattice-retrieval-engine/src/bm25/fusion.rs`, `rust/lattice-retrieval-engine/src/rerank.rs`, `rust/lattice-retrieval-engine/src/grounding.rs`를 한 번에 하나씩 바꾼다. 정답 데이터와 순위 변경을 같은 PR에서 조정하지 않는다.
- **신경망 실험** · `rust/lattice-retrieval-eval/src/rag_eval_dataset.rs`의 임베딩 주입 함수와 `rust/lattice-retrieval-eval/tests/neural_rag_eval.rs`의 무시된 시험을 연결한다. 시험 설명에 있는 `scripts/run_neural_retrieval_eval.py`는 현재 트리에 없다. Rust 평가용 실행기를 추가해 입력 추출 → 사전 검증한 ONNX 모델로 벡터 생성 → 후보 저장 → 재순위화 → 비교 보고 순으로 실행한다. `LATTICE_NEURAL_EVAL_DIR`에서 `embeddings.json`, `candidates.json`, `rerank_scores.json`을 교환한다. 모델 해시·차원·장비·데이터 버전·시간 모드별로 구분한다.
- **운영 전환** · 격리된 실행기에서 14회 연속 유효한 보고서를 모은 뒤 별도 임계치를 정한다. 장비 미배정, 모델 누락, 성능 미달을 구분한다. 질의 시 모델을 내려받지 않는다. 모델·차원이 달라지면 새 인덱스를 별도로 만들고 재검증한 후 전환한다. 실패하면 기존 인덱스와 키워드 검색을 유지한다.

### 5.3 검토·재실행·백업을 한 번에 시험한다

`rust/lattice-agent/src/kernel/workflow/sqlite_store.rs`, `rust/lattice-agent/src/kernel/workflow/recovery.rs`, `rust/lattice-agent/src/kernel/workflow/handoff.rs`를 대상으로 승인 대기, 실행 직후, 체크포인트 저장 직후에 각각 프로세스를 중단한다. 재개 시 SHA-256 멱등성 원장, 승인 토큰 상수 시간 비교, 이전 파일 스냅샷, `USED_BY_AGENT`와 `GENERATED_BY` 관계를 확인한다. 다른 작업 공간 또는 변경된 원장을 가진 인계는 거부한다.

`rust/lattice-platform-knowledge/src/portability/archive_sidecars.rs`와 `rust/lattice-platform-knowledge/src/portability/archive_restore.rs`에서 암호화한 `.latticebrain`을 빈 프로필에 복원한다. 그래프와 워크플로·기억 DB의 체크섬, 작업 규칙·버전·이벤트, 가정 분석, 컬렉션, 기억 검토의 행 수와 소유자를 비교한다. 거부된 기억은 `rust/lattice-memory/src/review.rs`에서 다시 제안되지 않아야 한다. 잘못된 암호와 손상 파일은 기존 데이터를 그대로 남겨야 한다. 새 스키마는 추가 방식으로 도입하며 복원 전 스냅샷으로 되돌리는 시험까지 통과해야 한다.

## 6. M3 · 화면과 확장 기능을 하나의 업무로 연결한다

대표 과제는 **분기별 견적서 비교**다. 합성 HWPX 견적서 두 건과 정정 PDF를 가져온다. 한 파일은 개인 전용으로 둔다. 금액 단위가 다른 두 표에서 근거를 찾고, 잘못된 추출을 고쳐 규칙을 시험하고, 손익분기점을 비교해 Evidence 시트가 있는 통합 문서를 만든다. 정정 전 문서나 다른 사용자의 비공개 표를 인용하면 실패다.

| 사용자 단계 | 구현 위치 | 완료 기준 |
|---|---|---|
| 첫 실행과 가져오기 | `frontend/src/AppRouteView.tsx`, `frontend/src/features/capture/ImportPanel.tsx`, `frontend/src/features/capture/CaptureStatusPanels.tsx` | 모델 없이도 샘플을 가져와 키워드로 찾는다. 모델과 OCR이 필요한 시점만 설명하고, 잘린 범위·재개 위치·공개 범위를 보인다 |
| 출처 검증 | `frontend/src/features/evidence/SourceFeedback.tsx`, `frontend/src/features/capture/DocumentLibrary.tsx`, `rust/lattice-api-brain/src/evidence_api/` | 주장 → 표의 행·셀 또는 PDF 쪽 → 원문으로 이동하고 뒤로 가면 이전 질문과 초점을 복구한다. 상충과 근거 부족을 구분한다 |
| 규칙 학습 | `frontend/src/features/act/TaughtTaskStudio.tsx`, `rust/lattice-api-brain/src/brain_api/task_specs.rs`, `rust/lattice-core/src/task_spec/draft.rs`, `rust/lattice-core/src/task_spec/adjudicate.rs` | 소유자 교정 전후와 실패 사례를 나란히 보인다. 문서 속 지시문은 규칙으로 채택하지 않는다. 근거가 없는 필드는 미결로 남긴다. 시험 통과 후 활성화하며 되돌리면 이전 스킬을 다시 투영한다 |
| 가정 분석과 내보내기 | `frontend/src/features/act/WhatIfPanel.tsx`, `rust/lattice-api-brain/src/brain_api/whatif.rs`, `rust/lattice-core/src/numeric.rs`, `rust/lattice-render/src/xlsx.rs` | 만·억 단위와 회계 음수를 정확한 소수로 처리한다. 다른 통화는 보류한다. 계산 영수증, 저장한 시나리오, 화면과 XLSX의 값을 대조한다. 가정이 사실 그래프에 섞이지 않는다 |
| 승인과 재개 | `frontend/src/features/act/RunInspector.tsx`, `frontend/src/features/act/StepTimeline.tsx`, `frontend/src/features/review/ReviewCard.tsx` | 실제·모의·검토 필요 상태, 승인할 변경 내역, 중지와 복구 지점을 표시한다. 기존 파일은 `rust/lattice-platform/src/governance/change_proposals.rs`에서 승인한 차이만 반영한다. 앱 재시작 뒤 중복 쓰기가 없어야 한다 |
| 네트워크 선택 | `frontend/src/components/NetworkBoundaryPanel.tsx`, `frontend/src/components/CloudProviderConfigForm.tsx` | 로컬 전용 여부, 저장 위치, 연결 확인과 비용 발생 가능성을 구분한다. 키를 다시 표시하지 않는다 |

React 19와 Vite 기반 화면은 `frontend/src/App.tsx`와 지연 로딩 경계를 유지한다. 서버 응답은 TanStack Query, 일시적 편집 상태는 Zustand로 구분한다. `frontend/src/queryClient.ts`의 `clearScopedClientState`를 로그아웃과 공간 전환 시험에 포함한다. 이전 공간에서 늦게 도착한 응답과 SSE가 새 화면을 채우지 못하게 한다. `npm run check:bundle` 실측 초기 JS는 gzip 기준 134.2 KiB다. 현재 상한 150 KiB를 유지하고 큰 지연 로딩 청크는 첫 사용 지연을 별도로 기록한다. 한국어·영어, 좁은 창, 200% 확대, 키보드와 화면 읽기 프로그램으로 확인한다.

### 데스크톱과 확장 연결

- **Tauri** · `src-tauri/src/topology.rs`가 포트를 정하고 `src-tauri/src/backend.rs`가 내장 게이트웨이와 작업 수명 주기를 관리한다. `src-tauri/tauri.conf.json`의 CSP와 `src-tauri/capabilities/default.json`의 허용 주소를 실제 정책과 자동 대조한다. 기본 4825, 첫 포트 사용 중, 마지막 4834만 가능, 10개 모두 사용 중, 탐색 직후 바인딩 실패를 `src-tauri/src/backend_tests.rs`에서 검사한다. 범위 밖으로 확장하지 않는다. 실제 연결 주소를 복사하고 재시도할 수 있게 한다.
- **VS Code** · `vscode-extension/package.json`의 기본 주소는 `localhost:4825`다. `vscode-extension/client.ts`, `vscode-extension/secrets.ts`, `vscode-extension/approvals.ts`, `vscode-extension/webviewSecurity.ts`에서 주소 변경 시 승인 캐시 폐기, 새 호스트 확인, 비밀 저장소와 웹뷰 메시지 검사를 묶는다. 편집 제안이 거절되면 원본과 편집기 선택 영역을 보존한다.
- **브라우저** · Manifest V3의 `browser-extension/manifest.json`과 `browser-extension/runtime.js`는 기본 포트와 추가 권한을 구분한다. 대체 포트를 사용자가 선택하면 해당 주소의 권한만 요청한다. `browser-extension/capture-page.js`와 `browser-extension/background.js`에서 선택 영역과 전송할 URL을 미리 보여 주고 권한 거부·철회 후 본문 전송 0건을 확인한다. 포트를 순회하며 토큰을 보내지 않는다.
- **CLI와 MCP** · `bin/ltcai.js`, `rust/lattice-host/src/cli/serve.rs`, `rust/lattice-platform-tools/src/toolsurface/mcp/dispatch.rs`에서 같은 자료의 인용 ID와 접근 거부를 대조한다. [표면별 기능표](docs/SURFACE_PARITY.md)에 실행·조회·Studio로 이동·미지원 상태를 구분한다.

**사용성 시험** · `tests/e2e/sidecar-first-value.spec.js`에 실서비스 데이터가 없는 예제를 연결한다. 첫 실행 참가자 10명 중 8명 이상이 도움 없이 5분 안에 첫 근거를 열고, 복귀 참가자 10명 중 9명 이상이 중단한 작업을 찾아 재개하는 것을 목표로 한다. 실패 원인을 모델 준비, 탐색, 권한, 근거 위치로 나눠 다음 반복에 반영한다. 사용자가 동의한 시험에서만 측정한다.

## 7. M4 · 모델 실행 비용과 장시간 안정성

**Python 경계** · `bin/ltcai.js`는 Apple Silicon에서 MLX를 명시적으로 요청할 때 설치하며 기존 환경은 재사용할 수 있다. `rust/fixtures/worker_allowlist.json`과 `latticeai/worker_app.py`의 계약은 GET `/health`, `/mlx/sysinfo`와 POST `/mlx/load`, `/mlx/unload`, `/mlx/generate`, `/mlx/stream`이다. Python 없는 실행은 `rust/lattice-host/tests/zero_worker_mode.rs`에서 계속 검증한다.

1. 현재 Metal 작업은 잠금으로 직렬화하고 스트림 생산자는 크기 제한이 없는 `asyncio.Queue`에 보낸다. 큐 용량과 대기 시간을 제한하고 생산자가 소비자를 기다리는 동안 취소 신호를 확인하게 한다. 큐만 제한한 채 `put_nowait`를 유지하면 프레임을 잃을 수 있다. 느린 소비자, 가득 찬 상태에서 취소, 다음 요청의 잠금 획득을 `tests/unit/test_mlx_worker_engine.py`로 검증한다.
2. `latticeai/mlx_options.py`, `latticeai/mlx_prompt_cache.py`, `latticeai/mlx_prefix_cache.py`와 `rust/lattice-resource/src/ledger.rs`, `rust/lattice-resource/src/pressure.rs`, `rust/lattice-resource/src/slots.rs`를 연결해 텍스트·이미지 캐시의 적중, 축출, 반환 메모리를 기록한다. 모델·세션·작업 공간 변경 후 이전 문맥이 재사용되지 않는지 검증한다.
3. `rust/lattice-engine/src/protocol.rs`, `rust/lattice-engine/src/sidecar.rs`, `rust/lattice-engine-sys/src/native.rs`에서 프로토콜 버전, 잘못된 프레임, 사이드카 중단, 세션 종료를 시험한다. `native-llama` 기능과 기본 빌드를 분리한다. `rust/lattice-backends/data/llama_server_pin.json` 갱신은 이전 빌드와 같은 입력으로 비교한 후 진행한다. 새 FFI는 경계에서 길이와 수명을 검증한다.
4. `rust/lattice-bench/src/lib.rs`의 고정 입력과 `scripts/benchmark_mlx_kv.py`, `scripts/compare_gguf_kv.py`, `scripts/compare_speculative.py`를 활용한다. Apple Silicon, Linux CPU, Windows x64를 분리하고 장비·메모리·모델 해시·양자화·문맥 길이를 기록한다. 동일 조건에서 초기 실행과 캐시 재사용을 각각 30회 이상 측정한다.

**승격 기준 제안** · 동일 장비의 직전 안정 버전 대비 첫 토큰 시간 p95와 최대 RSS가 각각 10% 넘게 악화되면 재측정한다. 두 번 연속 악화되면 최적화를 끈다. 100회 취소·재시작 뒤 남은 자식 프로세스와 잠긴 슬롯은 0개여야 한다. 8시간 혼합 부하에서 유휴 복귀 후 메모리와 큐 길이를 비교한다. 속도 향상과 함께 M2 품질 기준을 통과한 결과만 채택한다.

## 8. M5 · 수요가 확인된 확장 하나만 선택한다

| 후보 | 시작 조건 | 실험과 중단 기준 |
|---|---|---|
| 조직용 PostgreSQL·pgvector | 두 조직 이상이 다중 노드 쓰기를 요구하고 SQLite 병목을 재현 | `rust/lattice-platform-knowledge/src/portability/postgres.rs`는 현재 계획만 반환한다. `.github/workflows/postgres-integration.yml`은 수동으로 Rust 계획 검증을 실행한다. 이후 사본에 단방향 내보내기, 행·권한·시점·검색 대조, 복구 훈련 순으로 진행한다. 동등성을 증명하기 전에는 SQLite 단일 쓰기를 유지한다 |
| Windows·Linux 기기 조작 | 지원 요청과 전용 OS 시험 장비를 확보 | `rust/lattice-computer/src/stub.rs`, `rust/lattice-computer/src/permissions.rs`, `rust/lattice-computer/src/kill_switch.rs`를 기준으로 권한 표시와 즉시 중지부터 검증한다. 승인, 민감 화면 보호, 권한 철회가 불완전하면 미지원 상태를 유지한다 |
| 디스크 기반 int8 인덱스 | 10만·100만 벡터에서 메모리 초과가 반복 | `rust/lattice-hnsw/src/snapshot.rs`와 `rust/lattice-retrieval-engine/src/vector.rs`에서 brute·HNSW와 동일 질의로 비교한다. 기존 인덱스를 보존하고 새 형식은 별도 파일로 쓴다. RSS 25% 이상 절감, Recall@10 하락 0.01 이내, p95 지연 악화 10% 이내를 동시에 달성해야 한다 |

세 후보 모두 조건을 충족하지 않으면 M2의 상충 자료 검색과 M4의 취소 안정성에 투자한다. 기본 로컬 저장, 명시적 클라우드 선택, 외부 서비스의 로컬 내보내기 기반 연동은 유지한다.

## 9. 반복 실행과 인수 기준

아래는 저장소 루트에서 실행할 검증 절차다. 개별 PR은 변경한 경로부터 확인하고 통합 후보는 전체 행렬을 통과해야 한다. 서명·게시와 유료 모델 호출은 이 절차에 포함하지 않는다.

```bash
npm run docs:check-current
npm run docs:check-languages
npm run docs:check-links
npm run check:no-comments
npm run check:max-file-lines
npm run frontend:openapi:check
npm run typecheck
npm run test:frontend:coverage
npm run test:unit
npm run test:cli
npm run test:browser-extension
npm run test:vscode-extension
npm run build:assets
npm run check:bundle
npm run build:python
npm run test:visual
npm run test:e2e:sidecar
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

```bash
cd rust
cargo xtask bump-version --check
cargo xtask layers
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked -p lattice-host --test roadmap_section16_suite
LATTICE_CHAT_EVAL_REPORT="$PWD/target/chat_retrieval_report.json" \
  cargo test --locked --release -p lattice-retrieval-eval --test neural_rag_eval \
  the_chat_retriever_report_is_written_for_the_nightly_workflow -- --ignored --exact
```

- **PR마다** 변경 책임자, 실패 재현 입력, 수정 전후 지표, 권한·호환성 영향, 복구 명령 또는 전환 절차를 기록한다. Vitest의 기존 100% 기준을 유지한다. 화면 변화는 실제 사이드카 E2E와 모의 화면 시험을 구분한다.
- **릴리스마다** [보안 정책](SECURITY.md), [CI 지침](docs/CI_AND_RELEASE_GATES.md), [기능 현황](FEATURE_STATUS.md), [영문 README](README.md), [한국어 README](README.ko.md), [변경 이력](docs/CHANGELOG.md)과 해당 한국어 문서를 동기화한다. 실제 검사 명령은 `cargo xtask bump-version --check`다. `docs/CI_AND_RELEASE_GATES.md`와 `docs/OPERATIONS.md`의 이전 버전 도구 안내, `AGENTS.md`의 워커 재시도 설명, `ARCHITECTURE.md`의 엔진 어댑터 링크 문구를 한국어판과 함께 실제 경로로 갱신한다. 유지보수 병합은 `[skip release]`를 사용한다.
- **분기마다** 담당자가 기준 커밋, 시험 환경, 유효 표본 수, 실패한 범주, 복원 소요 시간, 미해결 위험을 정리한다. 실험 결과와 근거 PR이 있을 때만 [기존 로드맵](docs/ROADMAP.md)의 상태를 갱신한다. 지표 완화가 필요하면 원인과 대체 시험을 별도 검토한다.

첫 착수 항목은 PR 1의 ‘검사한 트리와 병합한 트리가 다른 경우’ 테스트다. 이 테스트가 실패를 잡아낸 뒤 설치기와 에이전트의 변경을 같은 증명 절차로 검증한다.
