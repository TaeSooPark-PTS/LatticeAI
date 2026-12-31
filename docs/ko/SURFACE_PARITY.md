[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../SURFACE_PARITY.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./SURFACE_PARITY.md)

# Lattice AI — 표면 패리티 매트릭스 (Surface Parity Matrix)

> **상태: 참고 문서**
> 도입: v9.9.4 (2026-07-25, 리뷰 Wave 1.4 "표면 패리티 체크리스트").
> 갱신: v9.9.7 — 표에 남아 있던 ✖ 갭을 **전부** 해소.
> 갱신: **v10.4.0 — 남아 있던 ◐(부분 제공)를 전부 해소.** 표에 ◐ 는 더 이상 없다.
> 갱신: **v15.4.0 — 은퇴한 Telegram 봇 열을 지금 실제로 제공되는 CLI(`ltcai`)와 MCP(`POST /mcp`, `ltcai mcp-stdio`) 표면으로 교체하고, 가르친 업무 스킬을 MCP에 합류.**
> 갱신: **v16.2.0 — Trusted Local Workspace**: 로컬 모델 허브(관리/HF/LM Studio/Ollama/사용자 폴더/옵트인 `~/Downloads` 읽기 전용 자동 탐색, 경로 직접 로드, 예산 기반 다중 모델 상주·LRU 축출·모델별 메모리 점유율, 워커/샌드박스 읽기 전용 외부 모델 루트, 옵트인 Anthropic Resumable Messages Beta)를 추가했습니다. 팩, 음성, 내 기기, 데이터 잠금, 결정, 되돌리기는 [기능 현황](FEATURE_STATUS.md)에 있습니다. 16.0.0부터: 10개 화면 UI/UX 전면 개편, Blender 5.3.1 `.glb` 7종 기반 Three.js PBR 3D 탐색기, 순수 Rust `.glb` 및 OS 강제 샌드박스 Blender `.blend` 내보내기 12개 `/api/spatial/*` 라우트, Muse Glimmer 1.5 (30B) + DFlash-2 + `POST /models/fit`, 실시간 `event: retrieval_edges` SSE, 백엔드-프런트엔드 100% 패리티, 41개 크레이트 역할·영향도 지도(`docs/ko/CRATE_MAP.md`) 반영.
> 목적: 각 표면(서피스)이 Brain 계약의 어디까지를 제공하는지 **정직하게** 기록한다.
> "앱마다 다른 Lattice"를 방지하는 기준표이며, 기능을 과장하지 않는다.

## 16.2.0 구현 경계

Lattice AI 16.2.0은 유지보수 부담이 적은 로컬 모델 런타임 경험에 집중합니다. 읽기 전용 로컬 모델 자동 탐색, 메모리 예산 기반 다중 모델 상주·LRU 자동 축출·전환 직렬화, 모델별 메모리 점유율을 표시하는 로컬 모델 허브 UI, MLX 워커·OS 샌드박스의 읽기 전용 외부 모델 허용 목록, 그리고 장기 실행 작업용 옵트인 Anthropic Resumable Messages Beta(`resumption-2026-10-08`)를 추가합니다. Brain 저장소 형식 5는 유지합니다. 업그레이드 전에 전체 데이터 디렉터리를 백업하세요.

Rust 워크스페이스는 6개 강제 계층의 41개 크레이트로 책임을 명확히 분리합니다([`docs/ko/CRATE_MAP.md`](./CRATE_MAP.md)). `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기·`POST /models/fit`·DFlash-2·`MmprojCompatCache`, `lattice-harness`는 정책 기반 실행 조정, `lattice-host::gateway::spatial`은 12개 `/api/spatial/*` 라우트를 담당합니다. 모든 백엔드 라우트와 SSE 이벤트는 웹 스튜디오 소비자와 1:1 연결되며 모든 프런트엔드 요청은 OpenAPI 계약과 일치합니다. Brain 저장소는 16.1.0에서 도입된 `KG_DB_FORMAT_VERSION = 5`를 유지하며, 16.0.0 저장소는 검증한 사본을 만든 뒤에 업그레이드합니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

## 견적서 비교와 접근 경계

- 웹과 데스크톱에서 Tab으로 예제 가져오기 버튼에 이동해 Enter를 누릅니다. 각 파일의 공개 범위와 추출 결과를 확인합니다. 인식 대기 중인 쪽과 잘린 본문은 전체 근거로 삼을 수 없습니다. 가정 분석에 입력한 출처는 사용자가 확인해야 합니다.
- 데스크톱은 4825부터 4834까지의 포트가 모두 사용 중이면 시작 오류를 표시합니다. 네트워크 설정에서 실제 주소를 복사할 수 있습니다.
- VS Code에서 연결 대상을 바꾸면 확인을 거치며 주소나 토큰이 바뀌면 기존 승인 정보를 지웁니다. 브라우저 확장은 전송 전에 미리보기를 제공하고 요청마다 선택한 주소의 권한을 다시 확인합니다.

## 표면 정의

| 표면 | 진입점 | 성격 |
| --- | --- | --- |
| Web `/app` | 로컬 호스트가 서빙하는 SPA (`static/app`) | 1차 표면 — 모든 기능의 기준 |
| Desktop | Tauri 셸 (`src-tauri/`) | 동일 SPA를 감싸는 셸 — 웹과 구조적 동일 |
| VS Code | `vscode-extension/` (`ltcai.*` 커맨드) | 에디터 보조 표면 |
| JetBrains | `jetbrains-plugin/` | 열린 파일을 알려 데스크톱 제어가 확인한 파일에만 입력하게 함. 자체 루프 단계는 없음 |
| Browser | `browser-extension/` | 캡처 + 회상 + 승인 가시성 (v9.9.7) |
| CLI | `ltcai` (`search`, `chat`, `ingest`, `models`, `index`, `backup`, `doctor`, `org`, `bundle`, `serve`, `mcp-stdio`, `stop`, `stream`) | 같은 호스트 API 위의 터미널 표면. Apple Silicon 밖에서는 Python 불필요 |
| MCP | `POST /mcp`(Streamable HTTP)와 `ltcai mcp-stdio` | 외부 에이전트용 읽기 전용 도구 표면: 지식·작업 공간 파일·설치/가르친 업무 스킬 |

## 네 가지 루프 순간 × 표면

✅ 제공 · ◐ 부분 제공 · — 미제공(의도) · ✖ 갭(백로그)

| 루프 순간 | Web `/app` | Desktop | VS Code | Browser | CLI | MCP |
| --- | --- | --- | --- | --- | --- | --- |
| 첫 저장 (Capture) | ✅ DnD·폴더·웹 수집, 품질 경고, 이어서 하는 폴더 작업 (v15.4.0) | ✅ (웹과 동일) | ✅ `sendToLattice` 파일/선택 + `captureFolder` 폴더 수집 (v10.4.0) | ✅ 페이지 캡처 (단일 목적) | ✅ `ltcai ingest <path> [--workspace] [--private]` | — (의도: 외부 에이전트는 읽기만, 수집은 사용자 행동) |
| 첫 회상 (Recall) | ✅ 하이브리드 검색 + grounding 배지 + 출처→청크 | ✅ (동일) | ✅ `askCurrentFile`/`askBrain` — 동일 `/chat` grounding 배지 | ✅ 팝업 질문 + 동일 grounding 배지 (v9.9.7) | ✅ `ltcai search` + `ltcai chat` (`--json` 출력에 서버 `grounding` 판정이 그대로 담김) | ✅ `knowledge_search`, `knowledge_tree` |
| 첫 산출물 (Artifact) | ✅ artifacts[] 카드·미리보기·Brain 기억 칩 | ✅ (동일) | ✅ `createFile` + `showArtifacts` 카드(보정/검증 플래그 포함, v10.4.0) | — (의도: 브라우저에서 파일 쓰기 없음) | — (의도: 산출물 검토는 웹이나 에디터에서) | — (의도: MCP 기본 도구는 읽기 전용이며 쓰기는 웹·에디터·에이전트 승인 뒤에만) |
| 첫 보호 (Approval) | ✅ 승인 카드 + TTL 카운트다운 + 재시작 생존 | ✅ (동일) | ✅ List/Approve/Reject 커맨드 + 토큰 캐시 | ✅ 대기 건수 표시 (승인은 웹에서, v9.9.7) | — (의도: 결정에는 웹·에디터가 가진 서명 토큰이 필요) | — (의도: 외부 에이전트가 자기 요청을 승인할 수 없음) |

## 기능 상세 × 표면

| 기능 | Web `/app` | Desktop | VS Code | Browser | CLI | MCP |
| --- | --- | --- | --- | --- | --- | --- |
| 에이전트 스텝 타임라인 (v9.9.4) | ✅ 라이브 SSE | ✅ | ✅ `runAgentLive` — `POST /agent` `stream:true`의 동일 `agent_step` 프레임 (v9.9.7) | — (의도) | ✅ `ltcai chat --stream`이 같은 SSE 조각 출력 | — (의도: MCP 호출은 단일 도구 결과) |
| 실행 결과 평문 설명 (v9.9.6) | ✅ 메시지 하단 노트 | ✅ | ✅ `runAgent` 출력 채널 | — (의도) | — (의도: CLI는 `/chat`을 부르며 실행 설명은 `/agent` 실행에 속함) | — (의도) |
| 근거 → 행동 원클릭 (v9.9.6) | ✅ 답변 근거 카드 | ✅ | ✅ `ltcai.evidenceActions` (v9.9.7) | — (의도) | — (의도: 원클릭에는 UI 필요) | — (의도) |
| 지식 정원 4화단 (v9.9.7) | ✅ 홈 패널 | ✅ | — (의도) | — (의도) | — (의도) | — (의도) |
| 폴더별 기억 상태 (v9.9.7) | ✅ Capture 카드 | ✅ | — (의도) | — (의도) | — (의도: `ltcai index status`는 공용 색인 대기열을 보고하며 폴더별 상세는 웹에서) | — (의도) |
| 음성 메모 캡처 (v9.9.7) | ✅ `POST /api/capture/voice` | ✅ | — (의도) | — (의도) | — (의도: 터미널 세션에는 마이크 없음) | — (의도) |
| 승인 재개 (`/agent/resume`) | ✅ | ✅ | ✅ `ltcai.approveAgent` / `rejectAgent` | — (의도) | — (의도: 서명 토큰은 웹·에디터에만) | — (의도) |
| 대기 중 승인 목록 (`GET /agent/approvals`, v9.9.4) | ✅ | ✅ | ✅ `ltcai.listApprovals` | ✅ 건수만 | — (의도) | — (의도) |
| Watch 상태 신호 (v9.9.4) | ✅ 홈 카드 | ✅ | — (의도) | — (의도) | — (의도: 감시 상태는 웹에서 보며 `ltcai index status`는 색인 대기열만 보고) | — (의도) |
| Review Center (제안 승인/거절) | ✅ | ✅ | ✅ `ltcai.reviewCenter` (409 충돌 정직 보고) | — (의도: 승인은 웹/에디터에서) | — (의도) | — (의도) |
| 예시로 업무 가르치기: 업무 규칙 (v15.4.0) | ✅ `/api/brain/task-specs/*` | ✅ | — (의도: 규칙은 웹에서 가르침) | — (의도) | — (의도) | ✅ 활성 업무 규칙이 `skill.*` 도구로 목록·호출됨 |
| 데모 코퍼스 First Value Loop | ✅ | ✅ | — (의도) | — (의도) | — (의도) | — (의도) |
| 모델 로드/추천 및 로컬 모델 허브 | ✅ 자동 탐색(관리/HF/LM Studio/Ollama/사용자 폴더/옵트인 `~/Downloads`), 경로 직접 로드, 다중 모델 상주·모델별 메모리 점유율 (v16.2.0) | ✅ | ✅ `loadModel` + 하드웨어 기반 추천·근거 (v10.4.0) | — (의도) | ✅ `ltcai models list/load/unload` (예산 기반 상주, 직렬 전환, 서버 정리 및 Ollama `keep_alive: 0`) | — (의도) |
| 백업과 검증 | ✅ 설정 | ✅ | — (의도) | — (의도) | ✅ `ltcai backup create` / `verify` (아카이브에 내구 워크플로·하네스 기억 DB 포함, v15.4.0) | — (의도) |
| 코드 편집 보조 (edit/explain/refactor/tests) | — (의도) | — (의도) | ✅ | — (의도) | — (의도) | — (의도: MCP는 읽기 전용 `list_dir`, `read_file`, `workspace_tree`, `grep`, `git_status`만 제공하며 수정은 검토된 제안으로) |
| 데이터 잠금, 보안 키, 암호화 백업, 작업 공간 완전 삭제, 가린 문서 공유 | ✅ 설정 (`/api/vault/*`, `/api/knowledge-graph/redacted/*`) | ✅ 보안 키만 제외. 키는 `localhost` 주소로 연 브라우저에서 사용 | — (의도적: 키와 삭제는 웹에서 결정) | — (의도적) | — (의도적: `ltcai doctor`와 `ltcai backup`은 기기 키로 암호화한 폴더를 열며, 복구 코드는 터미널에 입력하지 않음) | — (의도적: 외부 에이전트는 키를 갖거나 데이터를 지울 수 없음) |

## 규칙

1. **API 계약이 기준이다.** 모든 표면은 동일한 호스트 API를 소비한다. 표면별 전용 API를 만들지 않는다.
2. **◐/✖ 는 문서화된 상태로만 존재한다.** 새 기능을 Web에 추가할 때 이 표를 갱신하고, 다른 표면에 제공하지 않을 경우 "—(의도)" 인지 "✖(갭)" 인지 명시한다.
3. **✖ 갭은 릴리스 노트의 Honest Limitations 후보다.** v9.9.7 이후 표에 남은 ✖는 **없고**, v10.4.0 이후 ◐ 도 **없다**.
   - 남은 "—"는 전부 **설계 경계**이며, 각 항목에 이유를 함께 적는다. 예: 브라우저 확장은 파일을 쓰지 않으므로 산출물 생성이 없고, 승인 *결정*은 서명된 토큰이 필요한 흐름이라 웹과 에디터에서만 한다.
   - 경계를 새로 만들 때는 "왜 제공하지 않는가"를 이 문서에 남긴다. 이유 없는 "—"는 갭이지 경계가 아니다.
4. 릴리스마다 이 표를 검토한다 (release checklist의 docs 단계).

## 승인 메모

- **토큰은 GET `/agent/approvals`에 다시 내려가지 않는다** (보안). Web은 일시 중지 응답의 토큰을 클라이언트에 보관하고, VS Code도 동일하게 pause 응답의 토큰을 확장 세션 캐시에 둔다. 캐시에 없으면 붙여넣기 또는 웹 UI로 유도한다.
- CLI와 MCP는 승인 토큰을 받지 않으므로 멈춘 실행을 재개하거나 제안을 승인할 수 없다.

## VS Code 회상·검토 메모 (v9.9.6)

- **회상 배지**: `askCurrentFile` / `askBrain`은 웹과 동일한 `POST /chat` 응답의 `grounding` 판정을 그대로 읽는다. 판정이 없으면 "근거 있음"으로 승격하지 않고 `unknown`으로 보고한다 (`vscode-extension/surface.ts::groundingBadge`).
- **Review Center**: `ltcai.reviewCenter`는 웹과 같은 `/api/proposals` 표면을 쓴다. 승인은 검토한 내용 그대로 적용하고, 409(스테이징 이후 파일 변경)는 "아무것도 쓰지 않았다"고 정직하게 알린다.
- **스텝 요약**: `ltcai.runAgent`는 실행 후 `steps`/`created_files`/`explanation`을 출력 채널에 요약하고, `ltcai.runAgentLive`는 같은 `agent_step` 프레임을 실시간으로 보여 준다.
- 파싱 계약은 `tests/vscode-extension.test.cjs`가 호스트 페이로드 모양 그대로 검증한다.

## 이전 갭을 닫은 방법

- **VS Code 라이브 스텝** (v9.9.7): `POST /agent`에 `stream: true`가 생겨 웹이 채팅 경로로 받는 것과 같은 `agent_step` 프레임을 내보내고, 마지막 프레임의 터미널 페이로드는 JSON 응답과 동일하다.
- **VS Code 근거→행동** (v9.9.7): 회상 응답의 `grounding.cited`를 확장이 기억했다가 `/api/evidence/actions`로 보낸다.
- **Browser 확장** (v9.9.7): 캡처 전용 경계를 넘어 `/chat` 질문과 `agent/approvals` 대기 건수를 보여 준다. **판정을 로컬에서 계산하지 않는다.**
- **VS Code 폴더 수집·산출물 카드·모델 추천** (v10.4.0): 계약이 아니라 렌더링의 갭이었다. 같은 `POST /api/ingestion/folder`를 쓰고, `artifacts[]`를 그대로 읽으며(서버의 `valid=false`를 성공으로 승격하지 않음), 스캔이 있을 때만 `zero_config.recommend` 근거를 보여 준다.
- **MCP 가르친 업무 스킬** (v15.4.0): `POST /mcp`와 `ltcai mcp-stdio`의 `tools/list`·`tools/call`이 `data_dir/task_skills`에 투영된 활성 업무 규칙을 함께 다룬다. 이름이 겹치면 설치 스킬이 이기므로 가르친 규칙이 설치 도구를 가릴 수 없다.

## 은퇴한 표면

- **Telegram 봇**: Python 봇 어댑터와 함께 은퇴했다. 호스트는 관리자 준비 점검이 보고하는 기본 꺼짐 플래그 `LATTICEAI_ENABLE_TELEGRAM`만 남기며, 토큰만으로는 봇이 시작되지 않는다.

계약 테스트: `tests/vscode-extension.test.cjs`, `tests/browser-extension.test.cjs`, `rust/lattice-host/tests/cli_subcommands.rs`, `rust/lattice-platform-agent/tests/mcp_streamable.rs`. 전부 호스트 페이로드 모양 그대로 검증하며, 클라이언트가 서버 판정을 재계산하지 않는지도 함께 고정한다.

### 폴더 감시 제어

Capture에서 연결된 폴더 감시를 일시 정지하거나 다시 시작할 수 있습니다. 일시 정지하면 해당 소스의 새 백그라운드 작업을 예약하지 않고 이미 예약된 작업은 마칩니다. 다시 시작하면 정지 중 발생한 변경을 확인합니다. 인덱싱 대시보드에는 설정된 감시 상태와 감시기 사용 가능 여부가 각각 표시됩니다.
