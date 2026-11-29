[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v14.9.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v14.9.0.md)

# v14.9.0 — Native Paths, Inspectable Runs

2026-11-29

## 네이티브 Rust 실행 경로 (W8.1–W8.4)

- **네이티브 HNSW 벡터 인덱스 (`lattice-retrieval`):** 병목 구간이던 벡터 검색을 네이티브 HNSW로 전환하고 벡터 테이블 워터마크(`COUNT(*), MAX(indexed_at), SUM(rowid)`) 검증을 추가해 무관한 SQLite 쓰기 시 불필요한 인덱스 재구축을 건너뜁니다. 10,000벡터 후속 질의 p50 지연 시간이 `2.105 ms`에서 `0.092 ms`로(`22.78x` 향상) 단축되었으며, RAG recall@10 `0.99625` 및 churn recall@10 `1.000`을 달성했습니다.
- **네이티브 규칙 추출 (`lattice-core::extract`):** 개념 추출, 관계 트리플, 노드 타입 분류, 의미 항목 추출을 Rust로 이관해 고정 기준선 대비 `300/300` 동등성을 확인하고 LLM 응답 길이 상한 및 `extractor_fallback_reason` 메타데이터를 기록합니다.
- **네이티브 HTML 및 OOXML 파서 (`lattice-ingest::parse`):** HTML(닫히지 않은 `<head>` 복구 포함)과 OOXML(`.docx`, `.xlsx`, `.pptx`) 파싱을 Rust로 전환하고 문서 전용 크기 제한(항목 `64 MiB`, 확장 `128 MiB`)을 적용했습니다. `1,000`개 파일 폴더 수집 `3.27x`, DOCX `11.47x`, PPTX `42.00x`, 5만 셀 XLSX `10.78x` 가속을 실측했습니다.
- **네이티브 그래프 레이아웃 (`lattice-retrieval::graph_layout`):** 2D 힘 기반 그래프 좌표를 Rust에서 동시성 안전 LRU 캐시와 함께 계산해(`500`노드 워밍 캐시 p50 `0.285 ms`) 워크스페이스/사용자 접근 필터링 이후에 `MAX_EDGES` 상한을 적용합니다.

## 실행 검사기 · 저장된 검색 · 제어 가능성 강화 (W4, W6, W7)

- **내구성 워크플로 실행 검사기 (`RunInspector.tsx`, `StepTimeline.tsx`, `durable_runs.rs`):** 일회성 TTL 토큰 기반 단계 승인, 수동 단계 재시도(최대 3회 및 `manual_retries_remaining` 표시), 중단/재개 제어, `WorkspaceOsStore::try_mutate` 쓰기 실패 전파, `lattice.workflow.trace.v2` 트레이스 내보내기, 상시 마운트 라이브 알림 영역을 제공합니다.
- **저장된 검색 및 스마트 컬렉션 (`collections_api`, `SavedCollections.tsx`, `SaveSearchButton.tsx`, `CommandPalette.tsx`):** 검색 필터 저장, 소유자별 `CompletedRuns` 실행 영수증 격리, `run_watermark` 기반 신규 결과 집계, 삭제 확인 단계, Brain 홈 및 `Cmd/Ctrl+K` 고정 컬렉션 바로가기를 지원합니다.
- **공유 클라우드 예산 미터 및 폴더 감시 일시중지/재개 (W4):** `NetworkBoundaryPanel.tsx`에 실시간 `CloudBudgetMeter`를 연결하고 `FolderMemoryHealth.tsx`의 폴더 일시중지/재개가 `indexing_paused`/`indexing_resumed` 타임라인 이벤트를 남기도록 통합했습니다.

## 안전 아카이브 가져오기 · 유한 런타임 · 서명된 릴리스 게이트 (W1, W2, W3)

- **안전한 아카이브 가져오기 (`ArchiveImportControls.tsx`, `archive_restore.rs`):** Brain 돌보기와 설정에서 `merge`를 기본값으로 적용하고, `replace`는 드라이런 미리보기와 명시적 `confirm: true` 확인을 필수로 요구하며, 병합 시 `knowledge_sources`를 초기화하고 교체 스냅샷의 비인가 SQL 트리거/뷰를 차단하며 롤백 실패 시 기존 첨부를 복구 경로에 보존합니다.
- **유한 런타임 및 인증 영속성:** JSON/SSE 하이브리드 턴 전반에 토큰 예산을 원자적으로 예약·정산하고(`try_reserve_budget` / `settle_budget`), 감시 카탈로그를 원자적으로 저장하며, SCIM 사용자 비활성화 시 `try_save` 실패를 전파합니다(`ScimPolicyError::UserPersistence`).
- **정확 버전 릴리스 아티팩트 게이트:** `validate_release_artifacts.py`, `release_signing.py`, `release.yml`, `publish.yml`이 `14.9.0` 정확 파일명(`dist/ltcai-14.9.0-py3-none-any.whl`, `dist/ltcai-14.9.0.tar.gz`, `ltcai-14.9.0.tgz`, `dist/ltcai-14.9.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_14.9.0_aarch64.dmg`)을 강제 검증합니다.
