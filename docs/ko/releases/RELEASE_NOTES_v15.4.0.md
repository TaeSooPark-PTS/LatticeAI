[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.4.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.4.0.md)

# Lattice AI v15.4.0 — Teach by Example

릴리스 날짜: 2026-12-03

15.4.0에서는 잘 된 예시 하나로 반복 업무를 가르칠 수 있고, 그 결과를 정직하게 유지합니다. 규칙은 검토·시험·고정·되돌리기가 가능하고, 숫자는 정확한 십진수로 대조하며, 한 로컬 모델로 시작한 작업을 다른 모델이 이어 갈 수 있습니다. 각 기능을 어느 표면에서 쓸 수 있는지는 [표면 패리티](../SURFACE_PARITY.md)를 참고하세요.

## 주요 변경 사항

- 예시로 업무 가르치기: `lattice-core::task_spec`이 버전이 붙은 업무 명세(초안 → 시험 → 활성 → 은퇴, 소유자만 편집, 모델이 제안한 규칙 거부)를 저장하고, 시험 사례를 통과한 리비전만 활성화하며, 모든 실행에 리비전을 고정하고, 이전 활성 리비전으로 되돌립니다. 필드 판정기는 값을 원문 문장과 대조하고, 근거 없는 담당자는 ‘미정’으로 보고하며, 금액을 교차 확인하고, 문서 속 지시를 거부하며, 실패한 필드만 한 번 다시 시도합니다. `/api/brain/task-specs/*` 9개 경로를 OpenAPI 계약과 함께 제공하고, 정정은 `knowledge_corrections`에 기록하며, 활성 규칙은 `data_dir/task_skills` 아래 `skill.*` 패키지로 투영되어 에이전트 카탈로그·하네스 레지스트리·MCP에서 쓰입니다(이름이 겹치면 설치 스킬이 항상 우선). 웹 앱에는 롤백이 가능한 **작업 → 레시피 → 가르친 업무**가 추가됩니다.
- 숫자와 ‘만약에’: `lattice-core::numeric`이 천 단위 쉼표, 한글 단위(`천`, `만`, `억`, `조`), 회계식 음수와 부호를 근거 확인용 정확한 고정소수점 십진수로 정규화하고, `ComputedReceipt`가 Rust가 계산한 값을 1급 근거로 만듭니다. `lattice-core::scenario`와 `/api/brain/whatif/*`는 분기점과 순위를 계산하고 단위·통화가 맞지 않으면 유보하며, 시나리오는 사실 그래프와 분리된 `whatif_scenarios`에 저장됩니다. `lattice-render::xlsx`는 다중 시트 통합 문서, 자릿수별 숫자 서식을 쓰는 정확한 `Cell::Fixed` 값, 근거(Evidence) 시트를 추가합니다.
- 하네스: 약한 모델에는 캐스케이드 마지막 단계로 `ToolCallingMode::Guided`(번호 메뉴와 한 줄 인자, 필수 인자를 지어내지 않고 거부)를 쓰며, 표지 없는 평문 답을 최종 답으로 승격하지 않습니다. 측정 계약(`lattice-harness-api::measurement`)은 관찰 수·유효 기간·캐시 키와 함께 신호를 기록하고, 백엔드 프로버는 에이전트 파서로 번호 선택 시험을 채점합니다. `/harness/run`은 워크스페이스와 조회자를 해석해 다른 사용자의 비공개 문서가 검색되지 않게 하며, `skill.*` / `mcp.*` 카탈로그 도구가 하네스 레지스트리에 읽기 전용으로 투영됩니다.
- 내구 워크플로를 다른 모델에 넘길 수 있습니다. `kernel::workflow::handoff`가 완료 단계·열린 질문·근거 노드·승인 영수증을 SHA-256으로 결속한 `lattice.workflow.handoff.v1` 체크포인트를 만들고, `DurableWorkflowStore::accept_handoff`가 변조되었거나 다른 실행이거나 분기된 실행을 거부합니다.
- 기억과 검색: 하네스 기억의 승격과 강화된 대체는 `memory_reviews`에 대기했다가 승인 시에만 적용되며, 회상은 SQL에서 필터링하고 제한된 top-k를 유지합니다. 컬렉션 실행은 `collection_runs`(로컬 전용, 소유자당 128건)에 영속화되어 재시작 후에도 `change { first_run, changed, added, removed }`를 보고합니다. 구조 오버레이 노드는 `private` 가시성을 상속합니다.
- 수집: PDF 파싱이 중첩 폼 XObject를 순회하고 이미지 영역과 깨진 글리프를 세어 페이지와 문서를 텍스트·스캔·혼합·빈 페이지로 분류합니다. 스캔 페이지는 `LocalFilesState::with_ocr_provider`로 주입한 공급자에게 OCR을 요청합니다(OCR 엔진은 포함되지 않음). 폴더 작업은 계획과 페이지 커서를 체크포인트로 남기며, `job_resume`이 중단된 작업을 마지막 완료 경로 다음부터 이어 갑니다.
- 런타임: llama.cpp나 vLLM의 마지막 모델을 내리면 호스트가 띄운 서버 프로세스도 종료합니다(`process_released`). `ltcai`는 Apple Silicon에서 `LATTICEAI_ENABLE_MLX=1`일 때만 Python MLX 워커를 설치하고, 그 밖에서는 Python 프로세스 없이 실행됩니다. MLX 워커는 토큰을 증분 스트리밍하고, `mlx_vlm`에 시스템 프롬프트를 전달하며, temperature와 정지열을 적용하고, Metal 호출을 직렬화합니다. `.latticebrain` 백업은 이제 내구 워크플로·하네스 기억 데이터베이스와 장부 행 수를 담고, 체크섬 검증 후 복원 전 스냅샷을 남기고 복원합니다.
- 문서: 표면 패리티 표에서 은퇴한 Telegram 봇 열을 CLI와 MCP 표면으로 교체했습니다.

## 업그레이드 안내

- 새 테이블(`task_specs`, `task_spec_revisions`, `task_spec_events`, `whatif_scenarios`, `collection_runs`, `memory_reviews`)과 수집 작업 열 `plan_json`, `cursor`, `cursor_path`는 모두 추가형입니다. 기존 데이터베이스는 처음 사용할 때 제자리에서 마이그레이션되며 기존 내용을 다시 쓰지 않습니다.
- 15.4.0 이전에 시작한 폴더 작업에는 체크포인트가 없으므로 `job_resume`이 `not_resumable`로 보고합니다. 폴더 가져오기를 다시 시작하세요.
- 대기 중인 하네스 기억 승격은 이제 검토를 기다립니다. 계층 변경을 기대하기 전에 기억 검토 API로 승인하세요.
- Apple Silicon에서 MLX 워커를 쓰려면 처음 `ltcai`를 실행하기 전에 `LATTICEAI_ENABLE_MLX=1`을 설정하세요. 설정하지 않으면 실행기가 더 이상 Python 환경을 만들지 않습니다.
- 스캔된 PDF 페이지에는 OCR 공급자가 필요합니다. 공급자가 없으면 `scanned`로 분류되고 페이지 글자 없이 색인됩니다.

## 알려진 제한

- 앱에는 OCR 엔진이 포함되지 않습니다. 공급자 연결점은 있지만 기본값은 비어 있습니다.
- 모델 교대 체크포인트는 Rust API만 있고 HTTP 경로는 아직 없습니다.
- 에이전트의 스프레드시트 도구는 여전히 단일 시트를 씁니다. 다중 시트 통합 문서는 `lattice-render`로 제공됩니다.

## 정확한 버전 산출물

- `dist/ltcai-15.4.0-py3-none-any.whl`
- `dist/ltcai-15.4.0.tar.gz`
- `ltcai-15.4.0.tgz`
- `dist/ltcai-15.4.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.4.0_aarch64.dmg`
- `src-tauri/target/release/bundle/nsis/Lattice AI_15.4.0_x64-setup.exe`
- `src-tauri/target/release/bundle/msi/Lattice AI_15.4.0_x64_en-US.msi`
