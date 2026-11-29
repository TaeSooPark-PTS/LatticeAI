<div align="center">

[![English](https://img.shields.io/badge/English-Switch-475569?style=for-the-badge)](README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=for-the-badge)](README.ko.md)

# Lattice AI

**모델은 오늘 쓰는 목소리이고, 브레인은 평생 남는 나의 자산입니다.**

[![PyPI Version](https://img.shields.io/pypi/v/ltcai?label=PyPI)](https://pypi.org/project/ltcai/)
[![npm Version](https://img.shields.io/npm/v/ltcai?label=npm)](https://www.npmjs.com/package/ltcai)
[![VS Code Marketplace Version](https://vsmarketplacebadges.dev/version-short/parktaesoo.ltcai.svg)](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai)
[![Open VSX Version](https://img.shields.io/open-vsx/v/parktaesoo/ltcai?label=Open%20VSX)](https://open-vsx.org/extension/parktaesoo/ltcai)
[![CI Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/ci.yml)
[![CD Status](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml/badge.svg)](https://github.com/TaeSooPark-PTS/LatticeAI/actions/workflows/publish.yml)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

<br/>

![v15.0.0 Living Brain 둘러보기](output/release/v15.0.0/gifs/v15.0.0-living-brain-walkthrough.gif)

</div>

Lattice AI는 대화, 파일, 폴더, 노트, 웹 캡처를 내가 소유하는 단일 프라이빗 지식 그래프로 통합하는 **로컬 우선 디지털 브레인**입니다. 기본값은 100% 로컬 추론이며, 클라우드 모델 연결은 선택 사항입니다. 사용자의 명시적 동의 없이는 어떤 데이터도 기기 밖으로 전송되지 않습니다.

---

## 왜 Lattice AI인가요?

- **로컬 우선 디지털 브레인 & 하드웨어 자동 맞춤** — 모든 기억, 출처 이력, 그래프 관계는 로컬 SQLite와 이식 가능한 암호화 `.latticebrain` 아카이브에 저장됩니다. 임베딩 기본값은 `auto`입니다. 로컬에 캐시된 **EmbeddingGemma 2**(`768d`, `pip install "ltcai[rag]"` 필요) 같은 모델이나 로컬 Ollama 임베딩 모델이 있으면 사용하고, 없으면 오프라인 결정론적 `lattice-local-hash-v1` 어휘/해시 임베더를 사용합니다. 모델 다운로드는 **실시간 SSE 진행률(`MB/s`, `ETA`)**을 표시합니다.
- **하이브리드 GraphRAG (BM25F + 벡터 + 2-Hop 지식 그래프 RRF)** — 한국어 조사 제거·CJK 바이그램·식별자 서브워드를 지원하는 필드 가중 Okapi BM25F, 밀집/서브워드 벡터 검색, 1-Hop/2-Hop 지식 그래프 구조 확장(`RELATES_TO`, `MENTIONS`, `PART_OF`, `[[위키링크]]`, `#태그`)을 Reciprocal Rank Fusion(RRF)으로 결합합니다.
- **제안 우선 안전 자율성 & 검토 센터** — 새 파일 생성 같은 추가 작업은 최소 마찰로 실행되고, 기존 사용자 파일 수정·삭제나 클라우드 추출 기억은 해시 검증된 **검토 센터** 제안으로 스테이징되어 전후 비교(diff) 승인 후에만 반영됩니다. 2B급 소형 로컬 모델도 가이드 프롬프트로 안전하게 동작하며, LLM이 로드되지 않은 상태의 워크플로우/에이전트 시뮬레이션은 모델을 호출하지 않는 **결정론적 LLM-free 동작**임을 명시합니다.
- **모든 화면에서 하나의 브레인** — **macOS 데스크톱 앱(`.dmg`)**, **웹 스튜디오(`/app`)**, **VS Code / Cursor / Open VSX 확장**, **브라우저 확장**, **`LTCAI` CLI**가 모두 동일한 로컬 브레인을 공유합니다.

---

## 범용 적응형 에이전트 하네스 벤치마크 (v13.4.0)

LatticeAI 13.4.0은 **범용 적응형 에이전트 하네스(Universal Adaptive Agent Harness)**(`rust/lattice-agent/src/kernel/`)를 도입합니다. 이 하네스는 모델별 하드코딩 분기(**Zero per-model code branches**) 없이도 소형 로컬 인스트럭션 튜닝 모델(0.5B ~ 7B 파라미터)이 도구 체인, 웹 탐색, 컴퓨터 유즈, 양방향 시간 축 RAG 그라운딩에서 프론티어 급의 안정성을 발휘하도록 지원합니다.

`Qwen2.5-0.5B-Instruct-Q4_K_M`을 대상으로 25개 실환경 벤치마크 태스크에 걸쳐 실측한 결과:

| 역량 카테고리 | Raw Baseline (하네스 미적용) | Standard Loop (v13.3) | 적응형 하네스 (v13.4.0) | 절대 개선폭 |
| :--- | :---: | :---: | :---: | :---: |
| **도구 호출 (Tool Calling)** | 20.0% (1/5) | 0.0% (0/5) | **80.0%** (4/5) | **+60.0 pp** |
| **웹 탐색 (Web Handling)** | 0.0% (0/5) | 80.0% (4/5) | **80.0%** (4/5) | **+80.0 pp** |
| **컴퓨터 유즈 (Computer Use)** | 0.0% (0/5) | 0.0% (0/5) | **100.0%** (5/5) | **+100.0 pp** |
| **답변 품질 (Answer Quality)** | 60.0% (3/5) | 20.0% (1/5) | **60.0%** (3/5) | **0.0 pp** (std 대비 +40 pp) |
| **RAG 그라운딩 (RAG Grounding)** | 60.0% (3/5) | 20.0% (1/5) | **100.0%** (5/5) | **+40.0 pp** (std 대비 +80 pp) |
| **전체 작업 통과율** | **28.0%** (7/25) | **24.0%** (6/25) | **84.0%** (21/25) | **+56.0 pp (상대 개선율 +200.0%)** |

실측 벤치마크 상세 보고서 및 재현 방법은 [docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md](docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md) (또는 [영문 정본](docs/ADAPTIVE_HARNESS_BENCHMARK.md))에서 확인할 수 있습니다.

---

## 빠른 시작

### 1. 데스크톱 앱 (macOS)

[GitHub Releases](https://github.com/TaeSooPark-PTS/LatticeAI/releases)에서 `Lattice AI_15.0.0_aarch64.dmg`를 내려받아 실행하세요.

### 2. 한 줄 명령 CLI & 웹 스튜디오

```bash
pip install ltcai          # 또는: npm install -g ltcai
LTCAI                      # http://127.0.0.1:4825/app 웹 스튜디오 실행
```

- **Apple Silicon 로컬 모델 (MLX)**: `pip install "ltcai[local]"`
- **EmbeddingGemma 2와 cross-encoder 재랭킹 (선택)**: `pip install "ltcai[rag]"` (가중치가 이미 캐시되어 있어야 하며 질의 시점에 내려받지 않습니다)
- **포인터 자동화 도구 (선택)**: `pip install "ltcai[pointer]"`

### 터미널에서 검색

```bash
ltcai search "릴리스 담당자" --sort newest --limit 5
```

실행 중인 서버에 질의해 타임스탬프가 있는 랭킹 결과를 출력합니다. 옵션: `--sort relevance|newest`, `--limit 1-100`, `--host`, `--port`. 인증이 필요하면 `LATTICEAI_API_TOKEN`을 설정하세요. 같은 `sort_by` 옵션을 검색 API, 커맨드 검색, MCP `knowledge_search` 도구에서도 사용할 수 있습니다. 이 명령은 npm 패키지에 포함됩니다.

### 3. 에디터 확장 (VS Code · Cursor · Antigravity)

[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=parktaesoo.ltcai) 또는 [Open VSX](https://open-vsx.org/extension/parktaesoo/ltcai)에서 `parktaesoo.ltcai`를 설치하면 에디터 안에서 바로 파일 동기화, 브레인 기반 질의, 변경 제안 검토를 수행할 수 있습니다.

### 처음 5분 흐름

1. **브레인 깨우기** — 로컬 소유자 프로필을 확인합니다.
2. **추천 로컬 모델 및 임베더 선택** — 내 하드웨어에 맞는 모델을 실시간 SSE 진행률과 함께 설치합니다.
3. **자료 담기** — 폴더, 문서, 노트, 웹페이지를 추가합니다.
4. **내 말로 질문하기** — 근거 출처, 지식 그래프 연결, 검토 센터 diff를 직접 확인합니다.

---

## 제품 둘러보기

| 온보딩 & 하드웨어 맞춤 추천 | 실시간 모델 라이브러리 & SSE 진행률 |
| --- | --- |
| ![추천 모델](output/release/v15.0.0/screenshots/02-recommended-models.png) | ![설치 및 로드 진행률](output/release/v15.0.0/screenshots/03-install-load-progress.png) |
| **브레인 채팅 홈** — 출처 근거가 함께 제시되는 답변 | **기억 그래프** — 2-Hop 개념 및 파일 연결 탐색 |
| ![브레인 채팅 홈](output/release/v15.0.0/screenshots/04-brain-chat-home.png) | ![기억 그래프](output/release/v15.0.0/screenshots/05-memory-graph.png) |
| **자료 수집 & 지식 여정** — 자료가 기억으로 정리되는 과정 | **검토 센터** — 모든 수정이 반영되기 전 diff 확인 |
| ![자료에서 기억으로](output/release/v15.0.0/screenshots/11-knowledge-journey.png) | ![검토 센터](output/release/v15.0.0/screenshots/12-review-center.png) |
| **브레인 연대기** — 성장 곡선, 히트맵, 일일 기록 | **자율성 다이얼 & 시스템** — 쉬운 언어로 제어하는 권한 |
| ![브레인 연대기](output/release/v15.0.0/screenshots/13-chronicle.png) | ![설정 화면](output/release/v15.0.0/screenshots/08-system.png) |

전체 화면 인덱스: [output/release/v15.0.0/SCREENSHOT_INDEX.md](output/release/v15.0.0/SCREENSHOT_INDEX.md) (로그인 및 라이브러리 화면: [01-login.png](output/release/v15.0.0/screenshots/01-login.png), [06-capture.png](output/release/v15.0.0/screenshots/06-capture.png), [07-model-library.png](output/release/v15.0.0/screenshots/07-model-library.png)).

---

## 한국어 문서 & 아키텍처 허브

| 영역 | 문서 | 주요 내용 |
| --- | --- | --- |
| **시작 가이드** | [docs/ko/ONBOARDING.md](docs/ko/ONBOARDING.md) | 처음 5분 제품 흐름 및 첫 실행 보장 |
| **제품 철학** | [docs/ko/WHY_LATTICE.md](docs/ko/WHY_LATTICE.md) | 개별 AI 모델보다 브레인이 오래 남아야 하는 이유 |
| **시스템 아키텍처** | [docs/ko/ARCHITECTURE.md](docs/ko/ARCHITECTURE.md) | `lattice-host` Rust 서버, 단일 `GraphWriter`, 16개 라우트 Python AI 워커 |
| **기능 현황** | [docs/ko/FEATURE_STATUS.md](docs/ko/FEATURE_STATUS.md) | 현재 출시된 기능과 정직한 시스템 한계 |
| **적응형 하네스 벤치마크** | [docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md](docs/ko/ADAPTIVE_HARNESS_BENCHMARK.md) | 25개 태스크 실측 보고서 (`Qwen2.5-0.5B-Instruct-Q4_K_M` `28.0% → 84.0%`) |
| **운영 & 셀프 호스팅** | [docs/ko/OPERATIONS.md](docs/ko/OPERATIONS.md) | 저장소 구조, `.latticebrain` 백업/복원, 공개 모드 체크리스트 |
| **엔터프라이즈 & 오픈 코어** | [docs/ko/ENTERPRISE.md](docs/ko/ENTERPRISE.md) | 오픈 코어 경계 및 [EDITION_STRATEGY.md](docs/ko/EDITION_STRATEGY.md) |
| **보안 & 프라이버시** | [docs/ko/SECURITY.md](docs/ko/SECURITY.md) · [docs/ko/PRIVACY.md](docs/ko/PRIVACY.md) | 위협 모델, 루프백 기본값, 외부 전송 감사, [TRUST_MODEL.md](docs/ko/TRUST_MODEL.md) |
| **기여자 가이드** | [docs/ko/DEVELOPMENT.md](docs/ko/DEVELOPMENT.md) · [docs/ko/CONTRIBUTING.md](docs/ko/CONTRIBUTING.md) | 로컬 빌드, Rust 크레이트 구조, 품질 게이트, [ROADMAP.md](docs/ko/ROADMAP.md) |
| **CI / CD & 릴리스 게이트** | [docs/ko/CI_AND_RELEASE_GATES.md](docs/ko/CI_AND_RELEASE_GATES.md) | CI 통과 강제, 자동 릴리스/CD 체이닝, 병렬 테스트 구조 |
| **릴리스 & 변경 이력** | [docs/ko/RELEASE.md](docs/ko/RELEASE.md) · [docs/ko/CHANGELOG.md](docs/ko/CHANGELOG.md) | 릴리스 절차, [RELEASE_NOTES.md](docs/ko/RELEASE_NOTES.md), 버전별 릴리스 노트 ([`docs/ko/releases/`](docs/ko/releases/README.md)) |

---

## 현재 릴리스

현재 최신 릴리스는 **15.0.0 — Native Runtime, Living Studio**입니다:

- **순수 Rust 런타임 · 렌더링 (`lattice-render`, `lattice-ingest`, `lattice-chat`):** 네이티브 `.docx`/`.xlsx`/`.pptx`/PDF 생성(`lattice-render`), Rust PDF 텍스트 추출(`360.68x` 가속) + 4개 Tree-sitter AST 청커, 직접 `llm_http`/`embed_http`, SQLite `cloud_budget_ledger`, Zero-Worker Supervisor 모드를 도입했습니다.
- **SIMD HNSW · 글로벌 GraphRAG · 3D 브레인 탐색기:** SIMD 가속 `LATHNSW1` 벡터, Leiden 커뮤니티 탐지 및 글로벌 GraphRAG(`/api/brain/communities`, `/api/search/global`), `dim=3d` 3D 그래프 레이아웃과 `CommunitiesPanel.tsx`, `?node=` 딥링크, `730`일 연대기, rAF 채팅 병합을 출시했습니다.
- **내구성 멀티에이전트 스튜디오 · 호스트 · 확장:** SQLite `durable_workflow_runs`, `MultiAgentRunner`(5역할 블랙보드 + 25개 네이티브 도구), 아웃바운드 MCP 클라이언트, SSE 스트리밍, `/api/realtime/ws` 재생, SQLite `audit_events` SIEM, ReactFlow DAG 스튜디오 + 선형 Myers diff, Python 워커 축소(`20 → 16` 라우트), 네이티브 `ltcai` CLI(`451` 경로/`496` 오퍼레이션), Tauri 2.11 트레이/단축키/딥링크, v15 VS Code·브라우저 확장을 통합했습니다.

상세 내용과 검증 결과는 [릴리스 노트](docs/ko/releases/RELEASE_NOTES_v15.0.0.md)를 참고하세요.

<details>
<summary>15.0.0 릴리스 노트 및 정확한 배포 아티팩트 목록</summary>

릴리스 가이드: [docs/ko/RELEASE.md](docs/ko/RELEASE.md) · 변경 이력: [docs/ko/CHANGELOG.md](docs/ko/CHANGELOG.md) · 상세 릴리스 노트: [docs/ko/releases/RELEASE_NOTES_v15.0.0.md](docs/ko/releases/RELEASE_NOTES_v15.0.0.md).

15.0.0 배포 아티팩트는 반드시 정확한 파일명만 사용합니다:

- `dist/ltcai-15.0.0-py3-none-any.whl`
- `dist/ltcai-15.0.0.tar.gz`
- `ltcai-15.0.0.tgz`
- `dist/ltcai-15.0.0.vsix`
- `src-tauri/target/release/bundle/dmg/Lattice AI_15.0.0_aarch64.dmg`

와일드카드(`dist/*`) 업로드는 금지됩니다. 패키지 레지스트리 배포는 `CI` 통과 후 `.github/workflows/release.yml` → `.github/workflows/publish.yml`(CD) 파이프라인을 통해 자동 검증·실행됩니다.

</details>

---

## 정직한 경계

- **기본값은 로컬**: SQLite가 실제 운영 브레인 저장소입니다. 클라우드 모델(`cli_oauth` 또는 `api_key`), 모델 다운로드, 브레인 네트워크, 업데이트 확인은 모두 사용자의 명시적 행동이 있어야만 동작합니다.
- **정직한 검색 & 시뮬레이션**: 로드된 LLM이 없을 때 에이전트/워크플로우 시뮬레이션은 모델을 호출하지 않는 결정론적 동작이며 화면에 명시됩니다. 벡터 검색 기본값은 네이티브 `hnsw`입니다(`datasets/rag_eval_v1.json` 검증 완료, `LATTICEAI_VECTOR_INDEX=brute`로 전수 검색 복원 가능).
- **안전한 삭제 & 코드 서명**: 감시 폴더 정리는 확인 후 지식 그래프에서만 제거하며 디스크 원본 파일은 삭제하지 않습니다. macOS `.dmg`는 ad-hoc 서명되므로 첫 실행 시 macOS Gatekeeper 허용 절차가 필요합니다. 남은 개선 항목은 [docs/ko/ROADMAP.md](docs/ko/ROADMAP.md) 및 [docs/ko/FEATURE_STATUS.md](docs/ko/FEATURE_STATUS.md)에 투명하게 기록합니다.
- **사용자별 개인정보**: 다중 사용자 모드에서 대화 파생 그래프 노드와 `private` 가시성 문서·노트는 소유자에게만 보이며, 기본 `workspace` 업로드는 같은 워크스페이스 내에서 공유됩니다.

---

## 릴리스 히스토리

이 저장소의 공개 릴리스 히스토리는 `v13.0.0+`(Rust 호스트 + 도메인 그룹 아키텍처)부터 유지됩니다. 한국어 요약은 [docs/ko/RELEASE_NOTES.md](docs/ko/RELEASE_NOTES.md), 버전별 상세 노트는 [docs/ko/releases/](docs/ko/releases/README.md)에서 확인할 수 있습니다.

| 버전 | 테마 | 릴리스 노트 |
| --- | --- | --- |
| 15.0.0 | Native Runtime, Living Studio | [RELEASE_NOTES_v15.0.0.md](docs/ko/releases/RELEASE_NOTES_v15.0.0.md) |
| 14.9.0 | Native Paths, Inspectable Runs | [RELEASE_NOTES_v14.9.0.md](docs/ko/releases/RELEASE_NOTES_v14.9.0.md) |
| 14.8.0 | Safe Restore, Reliable Runs | [RELEASE_NOTES_v14.8.0.md](docs/ko/releases/RELEASE_NOTES_v14.8.0.md) |
| 14.7.0 | Private Scope, Verified Index | [RELEASE_NOTES_v14.7.0.md](docs/ko/releases/RELEASE_NOTES_v14.7.0.md) |
| 14.6.0 | Within Your Scope | [RELEASE_NOTES_v14.6.0.md](docs/ko/releases/RELEASE_NOTES_v14.6.0.md) |
| 14.5.0 | Living Automations | [RELEASE_NOTES_v14.5.0.md](docs/ko/releases/RELEASE_NOTES_v14.5.0.md) |
| 14.4.0 | Measured Retrieval | [RELEASE_NOTES_v14.4.0.md](docs/ko/releases/RELEASE_NOTES_v14.4.0.md) |
| 14.3.0 | Temporal Synthesis | [RELEASE_NOTES_v14.3.0.md](docs/ko/releases/RELEASE_NOTES_v14.3.0.md) |
| 14.2.0 | Temporal Synthesis | [RELEASE_NOTES_v14.2.0.md](docs/ko/releases/RELEASE_NOTES_v14.2.0.md) |
| 14.1.2 | Living Synthesis | [RELEASE_NOTES_v14.1.2.md](docs/ko/releases/RELEASE_NOTES_v14.1.2.md) |
| 14.1.1 | Living Synthesis | [RELEASE_NOTES_v14.1.1.md](docs/ko/releases/RELEASE_NOTES_v14.1.1.md) |
| 14.1.0 | Living Synthesis | [RELEASE_NOTES_v14.1.0.md](docs/ko/releases/RELEASE_NOTES_v14.1.0.md) |
| 14.0.0 | Living Synthesis | [RELEASE_NOTES_v14.0.0.md](docs/ko/releases/RELEASE_NOTES_v14.0.0.md) |
| 13.9.0 | Living Synthesis | [RELEASE_NOTES_v13.9.0.md](docs/ko/releases/RELEASE_NOTES_v13.9.0.md) |
| 13.8.0 | Living Synthesis | [RELEASE_NOTES_v13.8.0.md](docs/ko/releases/RELEASE_NOTES_v13.8.0.md) |
| 13.7.2 | Living Synthesis | [RELEASE_NOTES_v13.7.2.md](docs/ko/releases/RELEASE_NOTES_v13.7.2.md) |
| 13.7.1 | Living Synthesis | [RELEASE_NOTES_v13.7.1.md](docs/ko/releases/RELEASE_NOTES_v13.7.1.md) |
| 13.7.0 | Living Synthesis | [RELEASE_NOTES_v13.7.0.md](docs/ko/releases/RELEASE_NOTES_v13.7.0.md) |
| 13.6.0 | Living Synthesis | [RELEASE_NOTES_v13.6.0.md](docs/ko/releases/RELEASE_NOTES_v13.6.0.md) |
| 13.5.0 | Living Synthesis | [RELEASE_NOTES_v13.5.0.md](docs/ko/releases/RELEASE_NOTES_v13.5.0.md) |
| 13.4.2 | Living Synthesis | [RELEASE_NOTES_v13.4.2.md](docs/ko/releases/RELEASE_NOTES_v13.4.2.md) |
| 13.4.1 | Living Synthesis | [RELEASE_NOTES_v13.4.1.md](docs/ko/releases/RELEASE_NOTES_v13.4.1.md) |
| 13.4.0 | Living Synthesis | [RELEASE_NOTES_v13.4.0.md](docs/ko/releases/RELEASE_NOTES_v13.4.0.md) |
| 13.3.1 | Living Synthesis | [RELEASE_NOTES_v13.3.1.md](docs/ko/releases/RELEASE_NOTES_v13.3.1.md) |
| 13.3.0 | Living Synthesis | [RELEASE_NOTES_v13.3.0.md](docs/ko/releases/RELEASE_NOTES_v13.3.0.md) |
| 13.2.1 | Living Synthesis | [RELEASE_NOTES_v13.2.1.md](docs/ko/releases/RELEASE_NOTES_v13.2.1.md) |
| 13.2.0 | Living Synthesis | [RELEASE_NOTES_v13.2.0.md](docs/ko/releases/RELEASE_NOTES_v13.2.0.md) |
| 13.1.0 | Living Synthesis | [RELEASE_NOTES_v13.1.0.md](docs/ko/releases/RELEASE_NOTES_v13.1.0.md) |
| 13.0.0 | Sovereign Synthesis | [RELEASE_NOTES_v13.0.0.md](docs/ko/releases/RELEASE_NOTES_v13.0.0.md) |
