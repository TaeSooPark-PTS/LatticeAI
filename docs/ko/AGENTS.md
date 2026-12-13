[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../AGENTS.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./AGENTS.md)

# LatticeAI 프로젝트 AGENTS.md

현재 릴리스: **15.8.0 — Verified Runtime & Studio**.

이 파일은 릴리스 문서 게이트(`scripts/check_current_release_docs.mjs`)의 일부입니다. 위 현재 릴리스 표기는 버전 상향(version bump)과 동일한 커밋에서 반드시 함께 업데이트되어야 하며, 이를 통해 릴리스 이후 `AGENTS.md`가 뒤처지는 현상을 방지합니다.

## 프로젝트 미션

LatticeAI는 로컬 우선(Local-first) AI 워크스페이스 플랫폼입니다.

주요 목표:

- 로컬 LLM 우선(Local LLM first)
- 지식 그래프(Knowledge Graph) 기반 워크플로
- 에이전트 런타임(Agent Runtime) 아키텍처
- 도구 레지스트리(Tool Registry) 아키텍처
- 개인 워크스페이스(Personal Workspace)
- 조직 워크스페이스(Organization Workspace)
- 보안 우선(Security-first) 설계
- 유지보수 가능한 모듈형 아키텍처

---

## 권장 리팩터링 우선순위

아키텍처 부채가 존재할 때 다음 순서로 우선순위를 둡니다.

1. `AgentRuntime` 추출
2. `ToolRegistry` 분리
3. 설정(Config) 중앙화
4. 서버 분해(Server decomposition)
5. 지식 그래프 안정화
6. 문서 동기화
7. UI 및 기능 고도화

---

## 사용자 작업 스타일

사용자는 자율적 실행(autonomous execution)을 선호합니다.

기본 행동 원칙:

- 질문하지 않고 합리적인 결정을 내립니다.
- 구현, 테스트, 빌드, 문서 동기화, 리뷰, 커밋, 푸시, 태그 생성, GitHub Release, CD 배포까지 중단 없이 진행합니다.
- 안전한 기본값이 존재할 때는 여러 선택지를 제시하지 않습니다.
- 일상적인 엔지니어링 작업에 대해 허가를 구하지 않습니다.
- 논의보다 행동을 우선합니다.
- 계획보다 구현을 우선합니다.
- 진행 상황 보고보다 작업 완수를 우선합니다.
- 최종 보고서만 제공합니다.

다음 경우에만 중단하고 확인을 요청합니다.

- 시크릿(Secrets)
- 자격 증명(Credentials)
- 프로덕션 서비스 인프라 배포
- 강제 푸시(Force push)
- 파괴적 작업(Destructive actions)
- 되돌릴 수 없는 작업(Irreversible operations)
- 안전한 기본값이 존재하지 않는 경우

---

## 실행 워크플로

기본 워크플로:

1. 분석(Analyze)
2. 설계(Design)
3. 구현(Implement)
4. 테스트(Test)
5. 빌드(Build)
6. 문서 동기화(Documentation Sync)
7. 리뷰(Review)
8. 커밋(Commit)
9. 푸시(Push)
10. 최종 보고서 작성(Final report only)

구현, 테스트, 빌드 검증, 관련 문서 동기화, 커밋, 푸시가 모두 끝나기 전까지 작업은 완료된 것이 아닙니다.

---

## 아키텍처 규칙

권장 사항:

- 의존성 주입(Dependency injection)
- 명시적 인터페이스(Explicit interfaces)
- 작고 집중된 모듈
- 런타임 컨텍스트 객체
- 레지스트리 기반 디스패치
- 설정 객체(Configuration objects)
- 전역 상태 대신 합성(Composition over global state)
- 테스트 가능한 경계(Testable boundaries)

지양 사항:

- 전역 가변 상태(Global mutable state)
- 거대한 단일 파일(Large monolithic files)
- 숨겨진 부수 효과(Hidden side effects)
- 중복된 비즈니스 로직
- 순환 의존성(Circular dependencies)
- 강한 결합(Tight coupling)

---

## 리팩터링 규칙

리팩터링 시 준수 사항:

- 코드를 새로 작성하기보다 이동하는 것을 우선합니다.
- 동작 변경이 명시적 목표가 아니라면 기존 동작을 보존합니다.
- 실용적인 범위 내에서 공개 API를 보존합니다.
- 안전할 때 죽은 코드(dead code)를 제거합니다.
- 더 이상 필요하지 않은 구형 호환성 계층을 제거합니다.
- 코드베이스를 처음보다 더 깨끗한 상태로 남깁니다.

---

## Rust 핵심 규칙

- `cargo check --workspace --all-targets`, `cargo clippy --workspace --all-targets -- -D warnings`, 워크스페이스 테스트를 실행하고 경고와 실패가 없어야 합니다. 일반 소스 주석과 린터 억제는 금지(`npm run check:no-comments`)하되, `unsafe` FFI·`seccomp`·샌드박스 안전 경계의 `// SAFETY:` 불변식 주석, Rust 공개 API `///`·`//!` 문서 주석, 코드로 표현할 수 없는 제약(플랫폼 특성, 보안상 절충)을 한 줄로 남기는 `// WHY:`(Python·셸은 `# WHY:`) 근거 주석만 예외적으로 허용하며 파일당 1,000줄 제한을 지킵니다. 모든 `unsafe {}` 블록과 `unsafe impl`에는 `// SAFETY:` 주석이 있어야 하며, 게이트는 모든 플랫폼의 `cfg` 코드에서, `clippy::undocumented_unsafe_blocks`는 호스트 타깃에서 이를 검사합니다. `// WHY:`는 이유만 적고 TODO나 코드 설명에는 쓰지 않습니다.
- 테스트 외 Rust 코드에서는 `unwrap()`과 `expect()` 대신 타입으로 정의된 오류를 전파합니다. 새 `unsafe`는 FFI에 한정하고 경계를 검증한 뒤 최종 보고서에 이유를 명시합니다.
- 큰 버퍼를 복제하기보다 `&T`로 빌리거나 `Arc<T>`로 공유합니다.
- 이월 금지(Zero Deferral): 작업과 검증을 이 변경에서 완료합니다. 외부 요인으로 막히면 완료로 처리하지 말고 정확한 장애 원인을 기록합니다.

### 네이티브 하네스 경계

`lattice-harness-api`는 인터페이스(`ActionableError`와 모달리티 계약 포함)를 정의하고 `lattice-harness`는 실행, 모델 백엔드, 검색, 메모리, 샌드박스, 데스크톱 조작, IPC, 평가를 조율합니다. 백엔드·검색·메모리·샌드박스·컴퓨터·IPC 전용 크레이트가 각 기능을 구현합니다. ONNX Runtime 텍스트·이미지 임베딩, 재랭킹, 이미지 캡셔닝, 텍스트-이미지 생성은 Rust 호스트가 담당하며, Python 워커는 이 기능이나 포인터 조작·도구 거버넌스를 담당하지 않습니다. 승인과 모델 미설치 상태를 명시적으로 처리하고 모델 자산은 사용 전에 SHA-256 검증을 거쳐 설치하며 질의 중 모델 파일을 내려받지 않습니다.

모든 코드 실행 경로는 `lattice-harness::sandbox::GovernedSandbox`를 거칩니다. 이 래퍼는 플랫폼 실행기(Seatbelt, bubblewrap과 seccomp-bpf, Job Object와 AppContainer)가 파일 시스템·네트워크·프로세스 제한 격리를 `enforced`로 보고하지 않으면 실행을 거부합니다. 새 격리 기능은 백엔드 안에서 판단하지 말고 `lattice-harness-api`의 `sandbox` 계약으로 표현하십시오. 백엔드를 쓸 수 없을 때 자식 프로세스를 샌드박스 없이 실행하는 경로를 추가하지 마십시오. 내장 엔진 로드는 로드하는 동안 슬롯 잠금을 잡지 않아야 하며, 취소되면 시작 상태를 되돌려야 합니다. [docs/ko/SANDBOX.md](SANDBOX.md)를 참고하세요.

Windows의 읽기 전용 CLI 도구는 시스템 공용 Git for Windows와 ripgrep의 고정 설치 경로에서만 찾습니다. 작업공간이나 사용자 PATH를 추가하거나 셸로 대체하지 마십시오.

## 지식 그래프 규칙

지식 그래프(Knowledge Graph) 변경 시 반드시 다음을 준수해야 합니다.

- 레거시 호환성 보존
- 파괴적 마이그레이션 지양
- 직접 변이(mutation)보다 재투영(reprojection) 우선
- 롤백 경로 유지(`rollback_entity_consolidation`, 되돌릴 수 있는 폴더 재구성)
- 동치성 및 이중 시간(bi-temporal) / 엔티티 해결 불변성 유지(`rust/lattice-core/src/{temporal.rs,entity_resolution.rs}`)
- 주장(claim) 단위 그라운딩, 대체된(superseded) 사실 배제, 분리된 RAG 평가 게이트 유지(`rust/lattice-retrieval-engine/src/grounding.rs`, `rust/lattice-retrieval-eval/src/rag_eval_grounded.rs`)
- 파일 및 브라우저 요청의 권한 검사는 `lattice-ingest`에서 수행한다. 폴더 감시 결과 대조, 청크 단위 증분 동기화, 표·페이지·OCR 출처는 `rust/lattice-ingest-core/src/{incremental_watch.rs,incremental_sync/,document_structure.rs}`에서 유지하며, 저장은 기존 `GraphWriter`를 거친다.
- 읽기 호환성 보존
- 마이그레이션 안전성 보존
- 단일 작성자 `GraphWriter` 보장 유지(`rust/lattice-core/src/graph_write/`)
- 새 장부(`task_specs`, `task_spec_revisions`, `task_spec_events`, `whatif_scenarios`, `collection_runs`, `memory_reviews`)는 추가형·로컬 전용으로 유지하고, 이 장부와 내구 워크플로·하네스 기억 사이드카 데이터베이스를 `.latticebrain` 백업에 계속 포함

---

## 에이전트 루프 및 내구성 워크플로 규칙 (9.6.0 / 13.2.0)

Rust 단일 에이전트 루프(`rust/lattice-agent/src/kernel/agentloop/`)와 내구성 DAG 워크플로 엔진(`rust/lattice-agent/src/kernel/workflow/`)은 관측 가능하고 평가됩니다. 이를 변경할 때는 다음 불변성을 유지해야 합니다.

- 모든 실행은 `LoopTrace`(`rust/lattice-agent/src/kernel/trace.rs`)를 포함합니다: LLM 호출, 파싱 오류(복구 여부 포함), 포맷 복구, 교정, 도구 실행 결과, 재시도. API는 각 에이전트 응답에 `loop`(트레이스 요약)를 반환하므로 이를 제거하거나 우회하지 마십시오.
- 내구성 다단계 워크플로(`rust/lattice-agent/src/kernel/workflow/`의 `DurableWorkflowStore`)는 모든 단계 전후에 원자적으로 체크포인트를 기록하고, 재시작 간 SHA-256 `idempotency_ledger` 리플레이를 강제하며, `requires_approval` 단계를 상수 시간 `WaitingApproval` 토큰 뒤에 게이트하고, 최종 실패 시 변이 이전 파일 스냅샷을 복원하며, `USED_BY_AGENT` / `GENERATED_BY` Brain 출처(provenance) 엣지를 방출합니다.
- 무상태 워커 연산 재시도는 `latticeai/api/worker_resilience.py`(`x-lattice-idempotency-key` 병합 및 단항 타임아웃 격리)와 짝을 이루는 `WorkerSeamClient::post_idempotent_json`(`rust/lattice-inference/src/worker.rs`, `lattice_inference::worker`로 직접 임포트)을 사용하며, `rust/lattice-host/tests/roadmap_section16_suite.rs`가 섹션 16.1~16.4 엔드투엔드 RAG, 이중 시간 진화, 클라우드 시크릿 파일 경계, 장애 복구 불변성을 고정합니다.
- 소형/약한 모델 허용 오차(tolerance)는 `lattice-agent-parse::parse::action::extract_action_details`에 위치합니다: think 블록 제거, 코드 펜스 추출, 객체 슬라이싱, 후행 쉼표 복구, Python 리터럴 복구. 새로운 복구 규칙은 결정론적이어야 하며 `repairs`에 보고되어야 합니다.
- 루프 검증기(verifier)는 실패 시 안전하게 닫힙니다(fail-closed): 검증할 수 없는 결과는 성공으로 보고되는 대신 `NEEDS_REVIEW`로 귀결되어 검토 대기열(review queue)로 들어갑니다. 이 로직은 `lattice-agent`(`kernel/agentloop/verification.rs`)에 있으며 해당 크레이트의 자체 테스트로 검증됩니다. `scripts/agent_eval.py`는 존재하지 않습니다(스크립트 모델 하니스는 CI 게이트 역할이 종료되어 11.8.0에서 삭제됨).
- 12.0.0부터 가장 큰 두 크레이트는 목적별로 그룹화되었으며, 모든 변경은 해당 주제를 나타내는 그룹에 속해야 합니다. `lattice-agent`는 `kernel` / `tools` / `surface` / `prompts`로(쓰기 정제는 `lattice-content` 크레이트가 담당), `lattice-platform`은 `workspaceos` / `toolsurface` / `governance` / `adminops` / `knowledge` / `modelops` / `shell`로 구성됩니다. 호스트는 `lattice-platform-knowledge`의 지식 라우트를 등록합니다. 워크스페이스 구성원 권한과 검토 저장소는 `lattice-platform-state`가 소유합니다. `lattice-platform-core`는 워크스페이스·관리·모델·셸 라우트를 소유하며 호출자는 이 크레이트를 직접 임포트합니다. 크레이트 간 `pub use lattice_*` 재수출은 폐지되었으므로 소유 크레이트에서 직접 임포트하십시오. 새 재수출이 생기면 `cargo xtask layers`가 실패하며, `lattice_harness_api::API_VERSION`과 `lattice_harness_api as api`만 남습니다. 세 크레이트 모두 에이전트에 의존하면 안 됩니다. 파일을 추가하기 전에 해당 그룹의 `mod.rs`를 읽어 무엇이 속하고 무엇이 절대 들어오면 안 되는지 확인하십시오. 크레이트 맵은 [`rust/lattice-agent/ARCHITECTURE.md`](./crates/lattice-agent-ARCHITECTURE.md)와 [`rust/lattice-platform/ARCHITECTURE.md`](./crates/lattice-platform-ARCHITECTURE.md)에 있으며, 기여자 가이드는 [`docs/DEVELOPMENT.md`](./DEVELOPMENT.md), 미해결 과제는 [`docs/ROADMAP.md`](./ROADMAP.md)에 있습니다.
- 에이전트 및 백엔드 프로브는 `lattice-agent-parse`의 디코더와 점수 함수를 공유합니다. 호출자는 `lattice_agent_parse`를 직접 임포트합니다. 전송, 캐시, 실행은 각 소유 크레이트에 둡니다.
- 에이전트 프로필(`standard` / `compact` / `guided`)은 모델 이름에서 추론하지 않고 `kernel/probe.rs`를 통해 **실측**합니다. 루프 어디에도 모델별 분기(per-model branch)를 추가하지 마십시오. 새로운 허용 오차는 동일하게 동작하는 모든 모델에서 작동해야 하며, 프로필 선택 다이얼은 루프 자체 파서가 실제 완성 결과를 채점하여 결정해야 합니다.
- 변경 거버넌스는 제안 우선(proposal-first, `lattice-agent` 커널 + `lattice-platform` 변경 제안)입니다. 추가적인 생성(additive create)은 최소한의 마찰로 실행되지만, 기존 파일의 수정/삭제는 검토 제안(출처 `change_proposal`)으로 스테이징되어 승인 시에만 검토된 내용 그대로 적용됩니다. 자율 실행 경로가 기존 사용자 콘텐츠를 직접 수정하거나 삭제하게 두지 마십시오.
- 가르친 업무 명세(`rust/lattice-core/src/task_spec/`)도 같은 규칙을 따릅니다. 명세는 소유자만 편집하고, 모델은 규칙을 *제안*만 할 수 있으며, 리비전은 시험 사례를 통과해야만 활성화되고, 모든 실행은 사용한 리비전을 고정하며, 롤백은 이전 활성 리비전을 되살리고 `data_dir/task_skills`의 `skill.*` 패키지를 다시 투영합니다. 필드 판정은 일치하는 원문 문장이 없는 값을 거부해(미정으로 보고) 하고, 문서 안에 적힌 지시를 규칙으로 채택하지 않아야 합니다. 모든 표면(에이전트 카탈로그, 하네스 레지스트리, MCP)에서 이름이 겹치면 설치 스킬이 가르친 스킬보다 항상 우선합니다.
- 하네스 기억 통합(`rust/lattice-memory/src/review.rs`)은 스스로 승격하거나 대체하지 않습니다. 둘 다 `memory_reviews`에 대기시키고 `approve_review`로만 적용하며, 거절된 검토는 다시 상정하지 않습니다.
- 모델 교대(`kernel/workflow/handoff.rs`)는 체크섬으로 결속됩니다(`lattice.workflow.handoff.v1`). 받는 쪽은 반드시 `verify_handoff` / `DurableWorkflowStore::accept_handoff`를 호출해야 하며, 이 함수는 변조된 본문, 다른 워크플로·워크스페이스, 그리고 체크포인트가 완료라고 보고한 단계가 더 이상 장부에 없는 실행을 거부합니다.

---

## 커밋 전 문서 동기화

사소하지 않은 모든 git 커밋 및 푸시 전에 문서 동기화를 수행합니다.

다음 작업에는 문서 동기화가 필수입니다.

- 버전 상향(Version bumps)
- 릴리스 작업
- 아키텍처 변경
- API 변경
- CLI 변경
- UI 변경
- VS Code 확장 변경
- 보안 / 권한 / 워크스페이스 변경
- 패키징 / CI / 릴리스 워크플로 변경

### 항상 확인할 문서

- `README.md`
- `RELEASE.md`
- `docs/CHANGELOG.md`

### 관련 시 확인할 문서

- `AGENTS.md`
- `SECURITY.md`
- `docs/ENTERPRISE.md`
- `docs/EDITION_STRATEGY.md`
- `vscode-extension/README.md`
- `docs/*.md`

### 버전 참조 규칙

버전 참조를 다음 세 가지로 분류합니다.

1. 현재 릴리스 참조
2. 과거 변경 로그 / 릴리스 이력
3. 예시 플레이스홀더

규칙:

- 현재 릴리스 참조는 대상 버전과 일치해야 합니다.
- 과거 변경 로그 항목은 이전 버전을 언급한다는 이유만으로 다시 작성하지 않습니다.
- 예시 명령어는 하드코딩된 구버전 대신 `X.Y.Z` 플레이스홀더를 우선 사용합니다.
- 구버전을 가리키는 오래된 `Current release`, `Latest`, `New in` 섹션을 남기지 않습니다.
- `dist/*`를 사용하는 안전하지 않은 배포 명령어를 남기지 않습니다.
- VSIX 배포 명령어는 `dist/ltcai-X.Y.Z.vsix`를 사용해야 합니다.

### 필수 문서 점검 명령어

문서나 릴리스/버전 동작이 영향을 받을 수 있을 때 커밋 전에 다음 점검을 실행합니다.

```bash
grep -R "Current release" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "Latest" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "New in 1\." -n README.md RELEASE.md docs/*.md vscode-extension/README.md 2>/dev/null || true
grep -R "dist/\*" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "ovsx publish ltcai-" -n README.md RELEASE.md docs/*.md SECURITY.md vscode-extension/README.md 2>/dev/null || true
grep -R "ltcai-[0-9]\+\.[0-9]\+\.[0-9]\+\.vsix" -n README.md RELEASE.md docs/*.md vscode-extension/README.md 2>/dev/null || true
```

릴리스 대상 버전이 정해진 경우, 이전 버전을 가리키는 오래된 현재 릴리스 참조가 없는지도 함께 점검합니다.

### 문서 업데이트 정책

릴리스 또는 아키텍처가 바뀌면 같은 변경에서 영향받는 영어·한국어 미러의 실제 본문을 모두 업데이트해야 합니다. 버전 문자열만 바꾸거나 한 줄 요약으로 관련 절의 본문 수정을 대체하는 것은 금지합니다. 코드 차이와 매니페스트를 README, 릴리스 노트, 변경 이력, AGENTS, 보안 정책, 아키텍처 및 크레이트 지도와 대조해 바뀐 책임, 신뢰 경계, 선행 조건과 설정·이전 절차를 해당 본문에 기록합니다.

커밋 전에 영어·한국어 활성 문서 전체를 `rg`로 검사해 삭제된 모듈, 폐기된 런타임 경로, 옛 의존성, 이전 버전을 현재처럼 쓰는 참조를 찾습니다. 활성 문서에 남은 낡은 참조가 0건일 때만 통과입니다. 역사 기록이라고 명확히 표시된 항목은 유지하고 검색어와 유지한 역사 기록을 보고합니다. `npm run docs:check-current`와 `npm run docs:check-languages`도 실행합니다.

명시적인 요청이 없는 한 별도의 문서 정리용 커밋을 따로 만들지 않습니다.

릴리스 커밋의 경우:

- README의 미디어는 대상 버전의 화면 자료를 가리킵니다. 다운로드는 GitHub 최신 릴리스로 연결합니다.
- `RELEASE.md`는 대상 릴리스를 설명해야 합니다.
- `docs/CHANGELOG.md`는 대상 릴리스 항목을 포함해야 합니다.
- GitHub Release 노트는 `RELEASE.md` / `CHANGELOG.md`와 일치해야 합니다.
- 패키지 배포 안내문은 대상 버전의 정확한 아티팩트 파일명을 사용해야 합니다.
- `twine upload dist/*`를 절대 문서화하지 마십시오.
- `dist/` 경로가 빠진 `ovsx publish ltcai-X.Y.Z.vsix`를 절대 문서화하지 마십시오.
- VS Code Marketplace 및 Open VSX 예시에는 `dist/ltcai-X.Y.Z.vsix`를 사용하십시오.

---

## 테스트 요구사항

Windows CI에서 여러 네이티브 명령을 한 PowerShell 단계에 연이어 실행하려면 PowerShell 7.4 이상을 사용하고 단계 시작 부분에 `$ErrorActionPreference = 'Stop'` 및 `$PSNativeCommandUseErrorActionPreference = $true`를 모두 설정합니다. 그렇지 않으면 이름을 붙인 별도 단계로 나눠 뒤 명령의 성공이 앞 명령의 실패를 가리지 않게 합니다.

완료 전 필수 사항:

- 영향받는 테스트 실행
- 유닛 테스트 실행
- 검증 체크 실행
- 빌드 검증 실행
- 완료 전 실패 항목 수정
- 중요한 신규 동작에 대한 테스트 추가

---

## 빌드 요구사항

해당되는 경우:

- Python 검증/빌드 체크 실행
- npm 검증/빌드 체크 실행
- 패키지 빌드 실행
- 아티팩트 정상 생성 확인
- 완료 보고 전 빌드 실패 수정

---

## 릴리스 요구사항

릴리스 작업 시:

- 모든 필수 버전 파일을 일관되게 상향
- 정확한 버전의 아티팩트만 생성
- 완료 보고 전 릴리스 아티팩트 검증
- 정확한 아티팩트 경로 사용
- 업로드 또는 릴리스 명령어에 `dist/*` 사용 금지
- `main`에는 PR, 핵심 CI 검사 전체 통과, 최신 베이스 반영을 필수로 설정합니다. 전체 CI 매트릭스는 `main` 대상 PR이나 수동 실행에서만 돕니다. `main` 푸시는 `release.yml`을 직접 실행하며, PR의 전체 CI 통과와 테스트한 트리가 머지 커밋과 일치하는지 확인합니다. `cargo xtask bump-version --check`, `docs:check-current`, `docs:check-languages`를 통과하면 태그와 해당 버전 산출물을 게시하고, 태그 트리를 독립 검증하는 `publish.yml`(CD)을 호출합니다. 유지보수·사전 릴리스 변경은 스쿼시 커밋 메시지에 `[skip release]`를 넣습니다. CI와 Release는 수동 실행을 계속 지원합니다. 여러 기여자가 합류하면 GitHub Merge Queue를 검토하되, 활성화 전에 `merge_group` CI 트리거와 큐 검증을 추가합니다.
- GitHub Markdown 문서를 언어별로 엄격히 분리하십시오(`npm run docs:check-languages`): 표준 루트 및 `docs/*.md` 파일은 순수 영어(한국어 언어 전환 배지 외부에는 한글 0자)여야 하며, 한국어 미러는 `README.ko.md` 및 `docs/ko/*.md`에 위치합니다.

예상 아티팩트 명명 규칙:

- `dist/ltcai-X.Y.Z-py3-none-any.whl`
- `dist/ltcai-X.Y.Z.tar.gz`
- `dist/ltcai-X.Y.Z.vsix`
- `ltcai-X.Y.Z.tgz`
- `src-tauri/target/release/bundle/dmg/Lattice AI_X.Y.Z_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_X.Y.Z_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_X.Y.Z_x64_en-US.msi`

수동 패키지 배포 명령어는 대상 버전의 정확한 파일명을 사용해야 합니다.

---

## Git 요구사항

작업이 완료되면:

- `git add`
- `git commit`
- `git push`

의미 있는 커밋 메시지를 사용하십시오.

완료된 작업을 커밋하지 않은 채 남겨두지 마십시오.

커밋된 작업을 푸시하지 않은 채 남겨두지 마십시오.

---

## 금지 사항

다음 행위는 금지됩니다.

- 명시적 요청 없이 라이브 프로덕션 서버 인프라 배포
- 강제 푸시(Force push)
- 정당한 사유 없이 롤백 경로 제거
- 대규모 리팩터링 후 테스트 생략
- 대규모 리팩터링 후 빌드 생략
- 릴리스/버전 작업 후 오래된 현재 릴리스 문서 방치
- 안전하지 않은 `dist/*` 배포 명령어 문서화
- 소스 코드에 어떤 종류의 주석도 작성하지 마세요(인라인 주석, 블록 주석, 독스트링, JSDoc, `# noqa`, `# type: ignore`, `// @ts-expect-error`, `// eslint-disable` 등 린터/타입 체커 억제 지시문 포함). 항상 근본 원인이 되는 코드를 직접 수정하세요 (`npm run check:no-comments`로 강제됨). 예외는 `// SAFETY:`, Rust `///`·`//!`, 한 줄짜리 `// WHY:` 근거 주석뿐입니다.

---

## 최종 보고서

최종 보고서만 제공하십시오.

포함할 항목:

1. 완료된 작업 요약
2. 아키텍처 변경 사항
3. 변경된 파일 목록
4. 실행한 테스트
5. 빌드 결과
6. 문서 동기화 결과
7. 점검한 Markdown 파일
8. 업데이트한 Markdown 파일
9. 수정한 오래된 현재 버전 참조
10. 의도적으로 보존한 과거 버전 참조
11. 커밋 해시
12. 푸시 결과
13. 남은 기술 부채
14. 리스크 또는 후속 조치 항목
15. 다음 권장 리팩터링

## 15.8.0 변경 사항

저장소에서 `npm ci`를 실행하면 Rust 계약 조각에서 OpenAPI 명세와 타입을 만듭니다. 계약을 수정한 뒤 `npm run frontend:openapi`를 실행하세요. 패키징과 화면 검사 전에 `npm run build:assets`를 실행합니다. 생성 파일은 커밋하지 않습니다.

멀티 에이전트 실행 시 목표와 함께 참조 문구를 입력합니다. 실행 모델에 이 문구가 전달됩니다. 검증자가 인용한 빌더 답변의 모든 주장을 로컬 근거 엔진이 확인해야 출처 배지가 표시됩니다. 참조 문구의 진위는 사용자가 확인해야 합니다. 근거가 없거나 숫자가 다르면 검토가 필요합니다.
