[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.0.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.0.0.md)

# v15.0.0 — Native Runtime, Living Studio

2026-11-29

Lattice AI `15.0.0`은 Rust 코어 크레이트, 호스트 게이트웨이, Python AI 워커 슬림화, 데스크톱 셸, 웹 스튜디오, VS Code 확장 및 브라우저 확장 전반을 재구성한 메이저 릴리스입니다.

## 순수 Rust 렌더링 · 파싱 · 직접 런타임 경로

- **순수 Rust 문서 렌더링(`lattice-render` 크레이트):** 10번째 Rust 워크스페이스 크레이트를 추가해 `.docx`, `.xlsx`, `.pptx`, PDF 결과물을 Python 워커 위임 없이 네이티브로 생성합니다.
- **네이티브 PDF 및 코드 AST 수집(`lattice-ingest`):** Python PDF 폴백을 순수 Rust PDF 추출기로 대체하고(`360.68x` 가속 실측), 구조화 코드 수집을 위한 Tree-sitter 4개 언어 AST 청커를 추가했습니다.
- **직접 HTTP LLM/임베딩 전송 & SQLite 클라우드 예산 원장(`lattice-chat`, `lattice-agent`, `lattice-core`):** `reqwest`(`rustls`) 기반 `llm_http`/`embed_http` 직접 전송, SQLite `cloud_budget_ledger` 원장 영속화, 워커 미필요 구간의 Zero-Worker Supervisor 동작을 구현했습니다.

## 살아있는 브레인 지능 · 커뮤니티 · 3D 탐색기

- **SIMD HNSW(`LATHNSW1`) & Leiden 글로벌 GraphRAG(`lattice-retrieval`):** 벡터 직렬화를 SIMD 가속 `LATHNSW1`로 고도화하고 Leiden 커뮤니티 탐지 및 글로벌 GraphRAG 엔드포인트(`/api/brain/communities`, `/api/search/global`)를 추가했습니다.
- **3D 브레인 탐색기 & 서버 레이아웃(`lattice-retrieval`, `frontend/src/features/brain3d/`):** 커뮤니티 색상이 반영되는 `dim=3d` 서버 계산 3D 레이아웃과 `CommunitiesPanel.tsx`, `?node=` 딥링크 포커스(`useAppBootstrap.ts`), `730`일 연대기(`MAX_TIMELINE_DAYS = 730`), `requestAnimationFrame` 채팅 스트림 버스트 병합(`useBrainChat.ts`)을 도입했습니다.

## 내구성 멀티에이전트 런타임 · 아웃바운드 MCP · 라이브 스튜디오

- **내구성 워크플로 실행, 5역할 블랙보드 & 25개 네이티브 도구(`lattice-agent`, `lattice-platform`):** SQLite `durable_workflow_runs`에 실행 상태를 영속화하고 `MultiAgentRunner`(`/agents/api/multi-agent/{run,runs,runs/{id},runs/{id}/events,runs/{id}/stop}`) 및 25개 Rust 읽기 전용 도구를 제공합니다.
- **아웃바운드 MCP 클라이언트, SSE 스트림 & 실시간 WebSocket:** stdio/HTTP 아웃바운드 MCP(`/mcp/servers/{id}/{discover,call}`), 워크플로 SSE 스트림(`/workflows/api/runs/{id}/stream`), `last_event_id` 재개를 지원하는 `/api/realtime/ws`를 추가했습니다.
- **SQLite SIEM 감사 & 워크플로/검토 스튜디오(`frontend/src/features/act/`, `proposalRebase.ts`):** 관리자 SIEM 내보내기를 SQLite `audit_events` + 실제 NDJSON/JSON 스트림(`/admin/enterprise/siem-export`)으로 전환하고, ReactFlow DAG 스튜디오·`StepInspectorDrawer`·`BlackboardView`·`MultiAgentPanel`, 선형 공간 Myers/Hirschberg diff를 출시했습니다.

## 호스트 통합 · 데스크톱 · 확장

- **Python 워커 경량화(`20 → 16` 라우트) & 네이티브 `ltcai` Rust CLI:** `lattice-host` 기준 **451개 경로 / 496개 오퍼레이션**을 통합 서빙하며 네이티브 `ltcai` Rust CLI(`rust/lattice-host/src/cli/`), `/host/metrics`, `x-request-id` 추적, Tauri 2.11 트레이·단축키·딥링크·폴더 선택기를 탑재했습니다.
- **VS Code 스튜디오 & 브라우저 확장(`v15.0.0`):** v15 호스트 엔드포인트 대응과 `15.0.0` 정확 배포 산출물(`dist/ltcai-15.0.0-py3-none-any.whl`, `dist/ltcai-15.0.0.tar.gz`, `ltcai-15.0.0.tgz`, `dist/ltcai-15.0.0.vsix`, `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.0_aarch64.dmg`)을 적용했습니다.
