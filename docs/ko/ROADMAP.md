[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../ROADMAP.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./ROADMAP.md)

# Lattice AI 갭 로드맵

> **상태: 참고 문서** — **v16.2.0 — Trusted Local Workspace** (2026-12-31) 기준으로 갱신된 갭 인벤토리입니다.

기준 시점: **2026-12-31**, **16.2.0 — Trusted Local Workspace** 트리 기준. 이 문서는 [`FEATURE_STATUS.md`](./FEATURE_STATUS.md), [`docs/SECURITY_AUDIT.md`](../SECURITY_AUDIT.md), 그리고 [`docs/ko/releases/README.md`](./releases/README.md)의 `v13.0.0+` 릴리스 노트에서 추려낸 실제 잔여 엔지니어링 과제를 추적합니다. 크레이트 소유권 및 변경 영향도 지도는 [`docs/ko/CRATE_MAP.md`](./CRATE_MAP.md), [`rust/lattice-agent/ARCHITECTURE.md`](../../rust/lattice-agent/ARCHITECTURE.md), [`rust/lattice-platform/ARCHITECTURE.md`](crates/lattice-platform-ARCHITECTURE.md)와 [`rust/lattice-platform-agent/ARCHITECTURE.md`](../../rust/lattice-platform-agent/ARCHITECTURE.md), 기여자 가이드는 [`docs/ko/DEVELOPMENT.md`](./DEVELOPMENT.md)를 참고하세요.

난이도: **S** 집중 변경 1건 · **M** 수직 슬라이스 · **L** 복합 프로그램(자격 증명, 모델 하네스, 인덱스 포맷 또는 플랫폼 포트).

---

## 16.2.0 구현 경계

Lattice AI 16.2.0은 불필요한 클라우드·에이전트 기능 확장 대신 유지보수 부담이 적은 로컬 모델 런타임 경험에 집중합니다. 읽기 전용 로컬 모델 자동 탐색(관리 폴더·Hugging Face 캐시·LM Studio·Ollama API·중복 제거 사용자 폴더·명시적 옵트인 `~/Downloads`), 메모리 예산 기반 다중 모델 상주 및 LRU 자동 축출·전환 직렬화, 모델별 메모리 점유율을 표시하는 로컬 모델 허브 UI, MLX 워커·OS 샌드박스의 읽기 전용 외부 모델 루트 허용 목록, 그리고 장기 실행 작업용 옵트인 Anthropic Resumable Messages Beta(`resumption-2026-10-08`, 재개/토큰/비용 상한)를 제공합니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

Rust 워크스페이스는 6개 강제 계층의 41개 크레이트로 책임을 명확히 분리합니다([`docs/ko/CRATE_MAP.md`](./CRATE_MAP.md)). `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기·`POST /models/fit`·DFlash-2·`MmprojCompatCache`, `lattice-harness`는 정책 기반 실행 조정, `lattice-render::spatial::glb`는 순수 Rust 3D `.glb` 내보내기, `lattice-host::gateway::spatial`은 OS 강제 샌드박스 Blender 5.3.1 `.blend` 내보내기를 포함한 12개 `/api/spatial/*` 라우트를 담당합니다. 웹 스튜디오는 10개 전면 개편 화면과 백엔드-프런트엔드 100% 패리티를 제공합니다. Brain 저장소는 16.1.0에서 도입된 `KG_DB_FORMAT_VERSION = 5`를 유지하며, 16.0.0 저장소는 검증한 사본을 만든 뒤에 업그레이드합니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

## 최근 완료 항목 (`v13.0.0` – `v16.2.0`) — 다시 열지 말 것

| 항목 | 출시 버전 | 해결 내용 |
| --- | --- | --- |
| 로컬 모델 자동 탐색, 예산 기반 다중 모델 상주, 로컬 모델 허브 UI, 읽기 전용 외부 모델 샌드박스 허용 목록, 옵트인 Anthropic Resumable Messages Beta | `16.2.0` | [릴리스 노트](releases/RELEASE_NOTES_v16.2.0.md)를 보세요. 관리/HF/LM Studio/Ollama/사용자 폴더/옵트인 `~/Downloads` 읽기 전용 탐색, 경로 직접 로드, `fit_planner` 다중 상주·LRU 축출·`TransitionGate`, 모델별 메모리 점유율 UI, 워커·Seatbelt·bwrap 정규화 읽기 전용 루트, 상한 기반 옵트인 `resumption-2026-10-08`을 제공합니다. |
| 샌드박스 네트워크 격리 강화, 공용 `sandbox_cmd.rs` 빌더, 옵트인 CRAG 웹 폴백·로컬 LLM 쿼리 재작성, 릴리스 CI 캐시 범위 축소 | `16.1.3` | [릴리스 노트](releases/RELEASE_NOTES_v16.1.3.md)를 보세요. |
| 알려진 취약점이 없는 서명, JSON, 글꼴 라이브러리와 Rust 잠금 파일 주간 검사 | `16.1.1` | [릴리스 노트](releases/RELEASE_NOTES_v16.1.1.md)를 보세요. 다른 라이브러리가 아직 쓰는, 관리되지 않는 라이브러리도 적혀 있습니다. |
| 되돌릴 수 있는 에이전트 실행, 샌드박스에서 도는 서명된 팩, 로컬 음성과 회의 기록, 결정 장부와 과거 날짜 질문, 데이터 폴더 암호화, 기기 연결, 조직 정책, 저장소 포맷 5 | `16.1.0` | [릴리스 노트](releases/RELEASE_NOTES_v16.1.0.md)를 보세요. 아직 재지 못했거나 끝나지 않은 것도 적혀 있습니다. |
| Spatial Intelligence Studio (3D Blender 5.3.1 `.glb`/`.blend`, 10개 화면 UI/UX 전면 개편, Muse Glimmer 1.5 30B + DFlash-2, `/models/fit`, `retrieval_edges` SSE, 백엔드-프런트엔드 100% 패리티, 33개 크레이트 영향도 지도) | `16.0.0` | Blender 5.3.1 프로시저럴 PBR `.glb` 7종, 순수 Rust `.glb` 및 `GovernedSandbox` Blender `.blend` 내보내기 12개 `/api/spatial/*` 라우트, Muse Glimmer 1.5 30B + DFlash-2 + `MmprojCompatCache`, 워커 없는 네이티브 `ChatWorker` 라우팅, Vitest 100%·150 KiB 이내 번들, `docs/ko/CRATE_MAP.md`를 완료했습니다. |
| 순수 Rust `lattice-render` · PDF/AST 수집 · 직접 HTTP LLM/임베딩 · SIMD `LATHNSW1` · Leiden 글로벌 GraphRAG · 3D 레이아웃 · `durable_workflow_runs` & `MultiAgentRunner` · 아웃바운드 MCP · WS/SSE · SIEM 감사 · ReactFlow 스튜디오 · 16개 라우트 워커 경량화 & 네이티브 CLI | `15.0.0` | `lattice-host`(`451` 경로 / `496` 오퍼레이션), 10개 Rust 크레이트, Python 워커 슬림화(`20 → 16`), 데스크톱/웹 스튜디오, VS Code 및 브라우저 확장을 포함한 v15.0.0 전체 8개 워크스트림을 완료했습니다. |
| 네이티브 Rust HNSW·추출·OOXML 파싱·그래프 레이아웃 | `14.9.0` | 1만 벡터 HNSW(`22.78x` p50), 규칙 추출(`300/300` 동등성), HTML/OOXML 파싱(`3.27x`–`42.00x`), 접근 필터 이후 엣지 상한을 적용하는 2D 그래프 레이아웃(`0.285 ms` 웜 p50)을 Rust로 전환했습니다. |
| 내구성 실행 검사기, 저장된 컬렉션 및 안전 아카이브 병합 | `14.9.0` | `RunInspector.tsx`/`StepTimeline.tsx` 단계 승인/3회 재시도/중단/재개/`trace.v2`, `collections_api`·`SavedCollections.tsx`·`CommandPalette.tsx`, 공유 `CloudBudgetMeter`, 폴더 감시 일시중지/재개, `merge` 기본 아카이브 가져오기를 출시했습니다. |
| 워크스페이스 내 비공개 문서 | `14.7.0` | `lattice-knowledge`(`viewer_scope.rs`, `graph_write/`), `lattice-retrieval`, `lattice-ingest`, `lattice-platform` 및 프론트엔드 수집 UI에 소유자 전용 `visibility`(`workspace`/`private`) 규칙과 소유자 범위 ID를 적용했습니다. |
| `LATTICEAI_VECTOR_INDEX` 기본값 전환 (`brute` → `hnsw`) | `14.7.0` | `datasets/rag_eval_v1.json` 기준 recall@10(`baseline=1.0000`, 5회 churn 라운드 `0.9991..0.9963`) 검증 후 기본값을 `hnsw`로 전환했습니다. |
| Hugging Face 리비전 `revision=` 고정 및 SHA-256 무결성 검증 | `14.7.0` | `hf_revisions.py`, `local_models.py`, `embedding_providers/{autodetect,text}.py`, `download.py` 전반에 리비전 고정 및 SHA-256/LFS 검증과 미고정 리포 제어 플래그를 완결했습니다. |
| 소형 모델(0.5B–2B) 다중 근거 합성 품질 향상 | `14.7.0` | `synthesis.rs`의 `[S1]`..`[Sn]` 구조화 근거 스캐폴드, 커버리지 보정 패스, 지시문 에코/단답 차단, fail-closed `NEEDS_REVIEW` 게이트를 모델별 분기 없이 추가했습니다. |
| Self-Model 추출용 선택적 LLM `refiner` | `14.7.0` | `LATTICEAI_SELF_MODEL_LLM_REFINER=1` 옵트인 시 `self_model_refiner.rs`가 비정형 프로필 사실을 검토 센터 제안으로 추가합니다. |
| Self-Model `open_keys` `snoozed` 회귀 테스트 | `14.7.0` | `desk_tests.rs`에서 `desk::open_keys_in`의 `snoozed` 중복 억제 동작을 검증했습니다. |
| 전용 Brain Network 공유 UI | `14.7.0` | `BrainGovernanceHub`에 `BrainNetworkPanel.tsx`와 `brainNetwork.ts`를 추가해 장치 신원, 피어 페어링·푸시, 서명 서브그래프 내보내기/스테이징을 지원합니다. |
| 소유자 범위 자동화 및 실시간 트리거 스케줄러 | `14.5.0` / `14.6.0` | `interval`/`brain_event` 트리거, 출처·신뢰 등급 랭킹, Obsidian 볼트 내보내기, 소유자 범위 `brain_event` 기본값을 출시했습니다. |
| Self-Model 및 브레인 거버넌스 UI 패널 | `13.1.0` / `13.9.0` | `SelfModelPanel`과 통합 `brain_api` OpenAPI 타입에 연결된 5개 지연 로드 브레인 거버넌스 패널(`IntegrityRepairPanel`, `EntityMergePanel`, `KnowledgeCorrectionsPanel`, `EmbeddingRegistryPanel`, `ClustersGapsPanel`)을 추가했습니다. |
| 협조적 모델 다운로드 취소 | `13.1.0` | `InstallScreen.tsx`와 `ModelsPanel.tsx`에 종단간 `AbortController` + HTTP `499` 취소와 바이트/파일명 SSE 진행률을 추가했습니다. |
| 서버 측 i18n 래칫 및 Rust 카탈로그 | `13.0.0` | 6/6 워커 라우터를 모두 잠그고 146개 Rust 서버 메시지를 `lattice_base::messages`로 통합해 `scripts/check_server_i18n.mjs`로 검증합니다. |
| 원클릭 되돌리기 가능한 폴더 재구성 | `13.0.0` | `reversible_reorganization.rs`와 `ReviewCard.tsx`가 폴더 정리 승인 시 원클릭 Undo 제안을 자동 생성합니다. |
| 단일 트랜잭션 검토 저장소 변경 & 영속 문서 세션 | `13.0.0` / `14.0.0` | 검토 상태 변경을 단일 트랜잭션으로 통합하고 `chat_document_sessions.json`을 논블로킹 `spawn_blocking`으로 영속화했습니다. |
| 브라우저 확장 서버 언어 동기화 | `13.1.0` | 브라우저 로캘에만 의존하지 않고 서버 언어 설정과 동기화하도록 개선했습니다. |
| 상한 HNSW·클라우드 예산 캐시 & `NativeHnswIndex` | `13.8.0` / `14.0.0` | 포이즈닝 복구를 갖춘 순수 Rust `NativeHnswIndex` LRU 캐시(32개 그래프)와 상한 `cloud/budget.rs`(4,096 스코프)를 도입했습니다. |
| 크로스 도메인 결합 제거 & 구형 호환성 맵 삭제 | `13.0.0` / `13.7.2` | `lattice-agent`와 `lattice-platform`의 평탄 크레이트 루트 `pub use` 호환성 맵을 삭제하고 `domain_boundaries.rs`로 정본 도메인 임포트를 강제했습니다. |
| 범용 적응형 에이전트 하네스(0.5B–7B 안정성) | `13.4.0` | 모델별 분기 없이 `Qwen2.5-0.5B-Instruct-Q4_K_M` 25개 태스크 실측 통과율을 `28.0% → 84.0%`로 끌어올렸습니다(`docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md`). |
| 실제 Windows Rust CI, macOS Tauri CI, Docker 스모크 & PR 시각 스모크 | `14.0.0` / `14.1.0` | `.github/workflows/ci.yml`에 `rust-windows`(`windows-latest`), `tauri-check`(`macos-latest`), 다이제스트 고정 `docker-smoke`, PR + `main` Playwright `visual` 스모크를 추가했습니다. |
| Rust ↔ Python UTC 편차 & Tauri 프로덕션 포트 이탈 | `14.1.0` | 다중 타임존에서 오프셋 없는 UTC(`YYYY-MM-DDTHH:MM:SS`)로 타임스탬프를 통일하고 `PortPolicy::PinnedProduction`으로 프로덕션 Tauri 포트를 `4825`에 고정했습니다. |
| 풀스택 정적 분석 강화(`BLE`, McCabe <= 20, TS `noUncheckedIndexedAccess`) | `14.1.0` | Python 전역 포괄적 `except Exception`을 제거하고 McCabe 상한을 `20`으로 낮추며 457건의 `noUncheckedIndexedAccess` TypeScript 오류를 Vitest 100%로 해결했습니다. |
| 제로 기술 부채 패스(`ruff format`, `C901` 예외 0건, fail-closed i18n 래칫, `Dockerfile` 위생) | `14.1.1` | Python 219개 파일 일괄 `ruff format .`(`.git-blame-ignore-revs` + CI `ruff format --check .`), `models.py`/`worker_compute.py` 분해 및 `pyproject.toml` `"C901"` 예외 전량 제거, `NON_ROUTER_HELPERS` 명시 등록으로 `check_server_i18n.mjs` `0 unclaimed` 잠금, `Dockerfile` `lattice-host` `--chown`/`--chmod` 명시를 완료했습니다. |

---

## P2 — 주요 플랫폼 및 검증 갭

| 항목 | 남은 이유 | 난이도 | 우선순위 | 제안 경로 |
| --- | --- | --- | --- | --- |
| **기본 서명·공증 macOS DMG** | `.github/workflows/release.yml`은 `APPLE_CERTIFICATE` 시크릿 구성 시 Developer ID 서명과 공증을 수행하지만, 미구성 시 ad-hoc 서명(최초 실행 시 Gatekeeper 허용 필요)으로 폴백합니다. | M | **P2** | 저장소에 Apple Developer ID 및 공증 시크릿을 구성합니다. macOS에서 `npm run release:validate:signed`로 생성한 DMG를 검증합니다. |
| **과금 `api_key` 라이브 완료 계약 테스트** | `api_key` 모드는 무과금 `GET /models` 라이브 프로브로 검증하고 실패 시 fail-closed 하며, 실제 채팅 E2E는 무과금 `cli_oauth`(`agy`/`grok`)와 목 계약 테스트로 커버됩니다. | S | **P2** | 전용 CI API 예산 확보 시 수동/예약 라이브 완료 스모크 1건을 추가하고 요청 단위 `local_only` 우선을 유지합니다. |
| **야간 실모델 RAG 평가 전용 러너** | `.github/workflows/nightly-rag-eval.yml`이 구성되어 엔드포인트 미설정 시 정직하게 `skipped`/`unavailable`을 보고하지만, 호스티드 GitHub 러너에는 Apple Silicon MLX/로컬 GPU가 없습니다. | L | **P2** | 셀프 호스티드 GPU/Apple Silicon 러너 또는 관리형 평가 엔드포인트를 연결해 야간 실모델 점수를 자동 발행합니다. |

---

## P3 — 정직한 개선 과제 및 선택 확장

| 항목 | 남은 이유 | 난이도 | 우선순위 | 제안 경로 |
| --- | --- | --- | --- | --- |
| **PostgreSQL / pgvector 라이브 마이그레이션** | SQLite WAL이 정본 단일 라이터이며 `postgres-integration.yml`은 Rust로 계획만 검증합니다. 실제 이전은 아직 지원하지 않습니다. | L | P3 | 다중 노드 조직 배포 수요가 발생할 때 구현하되, 무설정 로컬 기본값으로 SQLite를 유지합니다. |
| **macOS 외 네이티브 포인터 지원** | macOS는 이미 호스트가 주입하는 `lattice-computer` 액추에이터를 사용합니다. 다른 플랫폼에서는 현재 지원하지 않는다고 응답합니다. | L | P3 | 같은 수준의 승인·개인정보 보호·안전 거부를 테스트한 플랫폼만 네이티브 지원을 추가합니다. |
| **양자화 int8 벡터 백엔드 효율** | 10k 행 기준 SQLite 행 페치가 RSS 대부분을 차지해 메모리 절감 대비 `brute`보다 약 2.2배 느립니다. | L | P3 | 향후 디스크 상주 인덱스용 표현으로만 보류하고 `brute`/`hnsw`보다 권장하지 않습니다. |

---

## 설계 경계 — 닫아야 할 버그가 아님

아래 항목은 미해결 결함이 아니라 의도적인 제품 경계입니다:

- **텔레그램 브리지 및 SSO/OIDC 로그인 콜백**: `11.6.0`에서 제품 서버가 Rust(`lattice-host`)로 이전되며 은퇴했습니다. 비밀번호 로그인, 세션, 레이트 리미트, CSRF, SSO 설정 표면은 `lattice-auth`에 네이티브로 유지됩니다.
- **로컬 내보내기 전용 상호운용 브리지**: Notion 내보내기, 로컬 Git 로그, 로컬 `.eml`/`.ics` 파일만 처리하여 외부 OAuth 토큰 저장이나 백그라운드 벤더 동기화 데몬을 피합니다.
- **`POST /knowledge-graph/ingest` 텍스트 전용 계약**: 파일은 `/upload/document`로 업로드하며, HTML과 Office 형식은 Rust에서 읽고 PDF와 레거시 형식은 `/worker/parse`에 위임합니다.
- **비전·음성 모델 및 `ffmpeg` 미번들**: 선택적 디코더가 없을 때 설치 용량을 키우거나 출력을 꾸며내지 않고 정직하게 `unavailable`로 보고합니다.
- **Python 90% 라인 커버리지 하한 vs. 프론트엔드 100%**: [`docs/ko/DEVELOPMENT.md`](./DEVELOPMENT.md)에 명시된 의도적 비대칭입니다.
- **동결된 패리티 골든 (`rust/fixtures/**/FROZEN.md`)**: 바이트 단위 호환성 보호를 위해 원본 그대로 유지하며 의도된 신규 동작은 새 키나 새 테스트로 검증합니다.

---

## 로드맵 갱신 규칙

코드와 테스트가 실제로 머지된 후에만 항목을 **최근 완료 항목**으로 옮기고 해당 릴리스 노트에 기록합니다. 작업 전 미리 이 문서를 고치지 않습니다.

## 15.8.0 변경 사항

처음 열 때 SQLite 트랜잭션에서 기존 상태를 `workspace_fields`와 `workspace_entries`로 분리합니다. `workspace_os_state` 뷰에서 기존 읽기와 쓰기를 지원합니다. 이전 행은 `workspace_os_legacy`에 남습니다. 업그레이드 전에 백업하고 이전 버전으로 돌아갈 때 해당 백업을 복원하세요.

승인 카드에서 입력 단가를 지정하면 계획 텍스트의 예상 비용과 도구 단계 수가 표시됩니다. 실행 상세에서 같은 실행의 trace.v2 파일을 선택하면 현재 체크포인트와 상태, 시도 횟수 및 영수증 수를 비교합니다. 재생 중 도구를 실행하지 않습니다. 설정에서 네트워크 접근 범위를 확인하고 워크스페이스별 전송 모드를 선택할 수 있습니다. 클라우드를 허용한 대화에서는 전송 전에 문맥을 미리 볼 수 있습니다.
