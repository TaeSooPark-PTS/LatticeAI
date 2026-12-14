[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../AGENTS.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./AGENTS.md)

# LatticeAI 작업 지침

LatticeAI는 개인과 조직을 위한 로컬 우선 AI 작업 공간입니다.
로컬 모델, 지식 그래프 기반 작업 흐름, 보안, 모듈형 런타임과 도구 레지스트리를 우선합니다.

## 작업 방식

- 안전한 기본값을 선택해 자율적으로 진행하고 최종 결과만 보고합니다.
- 비밀 정보나 인증, 운영 인프라 작업, 파괴적이거나 되돌릴 수 없는 조치가 필요하거나 안전한 기본값이 없으면 중단합니다.
- 강제 푸시, 근거 없는 롤백 경로 삭제, 명시적 요청 없는 운영 인프라 배포를 금지합니다.
- 분석, 구현, 검증, 문서 동기화와 변경 검토를 거쳐 대상 파일을 스테이징하고 의미 있는 메시지로 커밋한 뒤 푸시합니다.
- 이번 변경에서 검증까지 끝냅니다. 외부 차단 요인과 남은 작업을 구체적으로 밝힙니다.

## 아키텍처

- 명시적 인터페이스, 의존성 주입, 런타임 컨텍스트, 설정 객체와 레지스트리 기반 호출을 우선합니다.
- 담당 범위가 분명하고 테스트하기 쉬운 작은 모듈을 조합합니다. 가변 전역 상태, 숨은 부작용, 중복 로직, 순환 의존과 강한 결합을 피합니다.
- 기존 코드를 옮기는 방식을 우선합니다. 작업상 필요한 변경 외에는 동작과 공개 API를 유지하고 안전할 때 미사용 코드와 낡은 호환 계층을 제거합니다.
- 파일을 추가하기 전에 담당 `mod.rs`를 읽습니다. [에이전트](../../rust/lattice-agent/ARCHITECTURE.md)와 [플랫폼](../../rust/lattice-platform-agent/ARCHITECTURE.md)
  지도, [개발 안내](DEVELOPMENT.md), [로드맵](ROADMAP.md)을 참고합니다.
- `lattice-agent`에서는 역할에 따라 `kernel`, `tools`, `surface`, `prompts`를 사용합니다. 쓰기 내용 정제는 `lattice-content`에서 처리합니다.
- 지식 라우트는 `lattice-platform-knowledge`, 구성원과 검토 저장소는 `lattice-platform-state`, 작업
  공간·관리·모델·셸 라우트는 `lattice-platform-core`에서 관리합니다. 세 크레이트 모두 에이전트 의존성을 두지 않습니다.
- 담당 크레이트에서 직접 가져옵니다. `cargo xtask layers`는 `lattice_harness_api::API_VERSION`과
  `lattice_harness_api as api` 외의 크레이트 간 `pub use lattice_*`를 거부합니다.

## 무주석 정책

`npm run check:no-comments`를 실행합니다. 일반 인라인·블록 주석, 독스트링, JSDoc과 `# noqa`, `# type: ignore`, `// @ts-expect-error`, `// eslint-disable` 같은 린트·타입 검사 억제를 금지합니다. 원인을 직접 수정합니다.

다음 예외만 허용합니다.

- 첫 줄 `#!/usr/bin/env ...`와 TypeScript `/// <reference ... />` 같은 기계 판독 지시문.
- Rust의 모든 `unsafe {}`와 `unsafe impl` 바로 앞에 FFI, seccomp-bpf, OS 샌드박스 또는 암호화·IPC 불변 조건을 기록하는
  필수 `// SAFETY: <reason>`. 게이트는 모든 플랫폼 구성을, `clippy::undocumented_unsafe_blocks`는 호스트를 검사합니다.
- 공개 크레이트와 모듈 API를 설명하는 Rust `///`와 `//!`.
- 플랫폼 특성이나 보안상 절충처럼 코드로 드러나지 않는 제약의 이유를 설명하는 한 줄짜리 `// WHY: <reason>`(Python과 셸은 `# WHY: <reason>`). TODO나 코드 동작 반복 설명에는 사용하지 않습니다.

## Rust와 네이티브 하네스

- Rust 파일은 1,000줄 이하로 유지합니다. 테스트 밖에서는 타입이 있는 오류를 전파하고 `unwrap()`과 `expect()`를 피합니다.
- 큰 버퍼는 `&T`로 빌리거나 `Arc<T>`로 공유합니다. 새 `unsafe`는 검증한 FFI 경계로 제한하고 보고서에 이유를 밝힙니다.
- `lattice-harness-api`는 `ActionableError`와 모달리티 등 계약을 정의합니다. `lattice-harness`는
  실행, 모델, 검색, 메모리, 샌드박스, 데스크톱 상호작용, IPC와 평가를 조율합니다. 구현은 전담 크레이트에 둡니다.
- Rust 호스트가 ONNX Runtime 텍스트·이미지 임베딩, 재순위화, 이미지 설명, 텍스트 기반 이미지 생성과 포인터·도구 통제를 담당합니다. Python 워커에는 두지 않습니다.
- 승인과 모델 누락을 명시합니다. 자산은 SHA-256 검증과 설치 후 사용하며 질의 중 모델을 내려받지 않습니다.
- 슬롯 잠금 밖에서 내장 엔진을 로드하고 취소 시 시작 상태를 초기화합니다.
- 모든 코드 실행은 `lattice-harness::sandbox::GovernedSandbox`를 거칩니다. 파일 시스템, 네트워크, 프로세스 제한이 모두 `enforced`여야 합니다. 격리 없는 자식 프로세스로 대체하지 않습니다.
- 격리 기능은 `lattice-harness-api` 샌드박스 계약에 정의합니다. Seatbelt, bubblewrap과 seccomp-bpf,
  또는 Job Object와 AppContainer를 사용합니다. [샌드박스 규칙](SANDBOX.md)을 따릅니다.
- Windows 읽기 전용 CLI 도구는 시스템 전체에 설치된 Git for Windows와 ripgrep의 고정 경로에서만 찾습니다. 작업 공간이나 사용자 PATH를 검색하거나 셸로 대체하지 않습니다.

## 지식 그래프

- 기존 데이터 읽기와 마이그레이션 안전성을 유지합니다. 파괴적 변경을 피하고 재투영을 우선합니다. `rollback_entity_consolidation`과 폴더 재구성 취소 기능을 유지합니다.
- `temporal.rs`와 `entity_resolution.rs`의 동치성, 이중 시간 이력과 엔터티 해소 불변 조건을 유지합니다.
- `grounding.rs`와 `rag_eval_grounded.rs`에서 주장별 근거 확인, 대체된 항목 제외와 독립된 RAG 평가 게이트를 유지합니다.
- 파일·브라우저 요청은 `lattice-ingest`에서 인가합니다. `lattice-ingest-core`에서 감시 상태 조정, 청크 단위 증분 동기화와 표·페이지·OCR 출처를 유지합니다.
- 단일 `GraphWriter`로 저장합니다. 다음 원장은 로컬에서만 추가 방식으로 관리합니다.
  - `task_specs`, `task_spec_revisions`, `task_spec_events`
  - `whatif_scenarios`, `collection_runs`, `memory_reviews`
- 해당 원장과 영속 워크플로 및 하네스 메모리 사이드카 데이터베이스를 `.latticebrain` 백업에 포함합니다.

## 에이전트 루프와 영속 워크플로 규칙

### 실행과 검증

- `lattice-agent/src/kernel/{agentloop,workflow}`의 단일 에이전트 루프와 영속 DAG를 관찰하고 평가할 수 있게 유지합니다.
- 모든 실행은 `kernel/trace.rs`의 `LoopTrace`에 LLM 호출, 복구 여부와 관계없는 파싱 오류, 형식 복구, 교정, 도구 결과와 재시도를 기록합니다. 모든 에이전트 응답에 `loop` 요약을 반환합니다.
- `kernel/agentloop/verification.rs`는 검증 실패 시 차단하고 크레이트 테스트로 보호합니다. 검증할 수 없는 결과는 `NEEDS_REVIEW`로 검토 대기열에 넣습니다.
- 에이전트와 백엔드 탐침은 `lattice-agent-parse`에서 디코딩과 채점 기능을 직접 가져와 공유합니다. 전송, 캐싱과 실행은 담당 크레이트에 둡니다.
- 사고 블록 제거, 코드 펜스 추출, 객체 분리, 후행 쉼표와 Python 리터럴 복구는 `parse::action::extract_action_details`에서 처리합니다. 모든 보정은 결정적이어야 하며 `repairs`에 기록합니다.
- `kernel/probe.rs`에서 루프 파서로 실제 응답을 채점해 `standard`, `compact`, `guided`를 선택합니다. 모델 이름별 분기를 금지하며 동작이 같으면 같은 보정을 적용합니다.

### 영속성과 복구

- `DurableWorkflowStore`는 각 단계 전후에 체크포인트를 원자적으로 저장하고 재시작 후 SHA-256 `idempotency_ledger` 재생을 강제합니다.
- `requires_approval` 단계는 `WaitingApproval` 토큰을 상수 시간으로 검사합니다. 최종 실패 시 변경
  전 파일 스냅샷을 복원합니다. Brain에 `USED_BY_AGENT`와 `GENERATED_BY` 출처 간선을 생성합니다.
- `kernel/workflow/handoff.rs`에서 `lattice.workflow.handoff.v1`의 체크섬을 계산합니다. 수신자는 `verify_handoff`
  또는 `DurableWorkflowStore::accept_handoff`로 변조, 워크플로·작업 공간 불일치와 실행 원장에 없는 완료 단계를 거부합니다.
- 무상태 연산 재시도는 `lattice_inference::worker`의 `WorkerSeamClient::post_idempotent_json`으로 명시적으로 활성화합니다.
  `latticeai/api/worker_resilience.py`에서 `x-lattice-idempotency-key` 요청 병합과 단일 호출 시간 초과 격리를 함께 적용합니다.
- `rust/lattice-host/tests/roadmap_section16_suite.rs`에서 종단 간 RAG, 이중 시간 변화, 클라우드 비밀 파일 경계와 장애 복구 검증을 유지합니다.

### 변경, 스킬과 메모리

- 새 파일 생성은 허용합니다. 기존 사용자 파일의 자동 수정·삭제에는 `change_proposal`이 필요합니다. 승인 후 검토한 변경만 그대로 적용합니다.
- `rust/lattice-knowledge/src/task_spec/`의 학습 명세는 소유자만 수정하며 모델은 규칙만 제안합니다. 시험 사례를 통과한 개정판만 활성화하고 각 실행에 사용한 개정판을 고정합니다.
- 롤백 시 이전 활성 개정판을 복원하고 `data_dir/task_skills` 아래에 `skill.*`를 다시 투영합니다. 에이전트 카탈로그, 하네스 레지스트리와 MCP에서 이름이 겹치면 설치된 스킬을 우선합니다.
- 일치하는 원문 문장이 없는 값은 미결로 보고합니다. 문서에 삽입된 지시는 규칙으로 채택하지 않습니다.
- `lattice-harness/src/memory/review.rs`의 승격과 대체는 `memory_reviews`에 제안합니다. `approve_review`만 적용할 수 있으며 거부된 검토는 다시 제안하지 않습니다.

## 검증과 빌드

- 중요한 동작 변경에 테스트를 추가합니다. 영향받는 테스트와 단위 테스트, 검증, 해당 Python·npm·패키지 빌드를 실행합니다. 산출물을 확인하고 실패를 수정합니다.
- `npm ci`로 OpenAPI 스키마와 타입을 생성합니다. 계약을 수정하면 `npm run frontend:openapi`를
  실행합니다. 패키징과 시각 테스트 전에 `npm run build:assets`를 실행합니다. 생성 파일은 Git에서 제외합니다.
- Rust 작업 공간 전체에서 경고와 실패가 없어야 합니다.

```bash
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- Windows CI에서는 PowerShell 7.4 이상에서 단계 시작 시 아래 두 설정을 모두 적용하는 경우에만 네이티브 명령을 한 단계에 묶습니다. 그 외에는 이름을 붙인 개별 단계로 나눕니다.

```powershell
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
```

## 문서 동기화

- 주요 커밋 전에 매니페스트와 코드를 `README.md`, `RELEASE.md`, `docs/CHANGELOG.md`와 대조합니다. 관련 정책, 아키텍처 지도, 확장 기능과 기업용 안내도 확인합니다.
- 릴리스, 아키텍처, API, CLI, UI, 확장, 권한, 작업 공간, 패키징과 CI의 관련 절을 같은 변경에서 수정합니다. 별도 문서 정리 커밋은 명시적 요청이 있을 때만 만듭니다.
- 영어 루트 문서와 `docs/*.md`에는 언어 배지 외에 한글을 쓰지 않습니다. 전체 내용을 `README.ko.md`와 `docs/ko/*.md`에 동일하게 반영합니다.
- 두 언어로 담당 범위, 신뢰 경계, 선행 조건, 설정과 이전 절차를 설명합니다. 버전 교체나 한 줄 요약만으로 끝내지 않습니다.
- `rg`로 활성 문서에서 삭제된 모듈, 런타임 경로, 폐기된 의존성과 오래된 현재 버전 표기를 찾습니다. 과거 기록을 유지하고 예시에는 `X.Y.Z`를 씁니다.
- 낡은 참조를 모두 정리하고 두 검사를 통과합니다.

```bash
npm run docs:check-current
npm run docs:check-languages
```

## 릴리스

- 버전을 일치시키고 릴리스 노트, 변경 이력과 GitHub Release를 맞춥니다. README 미디어는 대상 버전 증거를, 다운로드는 최신 GitHub 릴리스를 사용합니다.
- `main`에는 최신 상태의 PR과 모든 핵심 검사를 요구합니다. PR과 수동 실행에서는 전체 매트릭스를, 예약 실행에서는 시각 검사만 실행합니다.
- 병합 대기열을 활성화하기 전에 `merge_group` CI와 대기열 증거 검증을 추가합니다.
- `main` 푸시 시 `release.yml`은 PR 검사 통과와 테스트 트리·병합 트리 일치를 확인합니다. `cargo xtask bump-version --check`와 두 문서 검사를 실행한 뒤 태그와 산출물을 등록합니다.
- `publish.yml`은 태그 트리를 독립적으로 검증합니다. 릴리스는 수동 실행도 지원합니다. 유지보수와 사전 릴리스 스쿼시 메시지에는 `[skip release]`를 넣습니다.
- 정확한 버전의 산출물을 생성하고 검증합니다. 게시 명령에는 정확한 경로를 사용하며 `dist/*`를 금지합니다. Marketplace와 Open VSX 모두 아래 VSIX 경로를 씁니다.

```text
dist/ltcai-X.Y.Z-py3-none-any.whl
dist/ltcai-X.Y.Z.tar.gz
dist/ltcai-X.Y.Z.vsix
ltcai-X.Y.Z.tgz
src-tauri/target/release/bundle/dmg/Lattice AI_X.Y.Z_aarch64.dmg
src-tauri/target/release/bundle/nsis/Lattice AI_X.Y.Z_x64-setup.exe
src-tauri/target/release/bundle/msi/Lattice AI_X.Y.Z_x64_en-US.msi
```

## 최종 보고

- 작업 내용, 아키텍처, 변경 파일, 테스트, 검증과 빌드 결과를 요약합니다.
- 확인·수정한 마크다운 파일, 검색어, 수정한 낡은 참조와 보존한 과거 기록을 명시합니다.
- 커밋 해시, 푸시 결과, 기술 부채, 위험과 다음 권장 리팩터링을 포함합니다.
