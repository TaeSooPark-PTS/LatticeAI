[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../browser-extension/README.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./BROWSER_EXTENSION.md)

# Lattice AI — 브라우저 확장 (Manifest V3)

현재 릴리스: **15.9.0 — Lean 28-Crate Core & Native Engine**.

**로컬** Lattice AI 지식 그래프를 위한 경량 Chrome/Edge(Manifest V3) 확장 프로그램입니다. 클라우드 모델 연동은 호스트 측에 머무르며(선택 사항, 기본값 로컬), 이 확장은 오직 `127.0.0.1`로만 요청을 보냅니다. 핵심 기능은 세 가지입니다.

1. **캡처 (Capture)** — 현재 보고 있는 웹 페이지를 지식 그래프로 전송합니다.
2. **회상 (Recall)** — Brain에 질문하고 답변에 대한 *서버 자체의* 근거 검증(grounding) 판정을 확인합니다.
3. **승인 (Approvals)** — 승인 대기 중인 에이전트 실행 건수를 표시하여 일시 정지된 실행을 놓치지 않도록 합니다.

회상과 승인은 다른 모든 클라이언트 표면과 동일한 `/chat` 및 `/agent/approvals` 엔드포인트를 사용합니다. 확장은 근거 검증 판정을 자체 계산하지 않으며, 판정이 누락된 경우 절대 "근거 있음"으로 표시하지 않고 "근거 확인 불가"로 표시합니다.

## 15.9.0 구현 경계

Rust 워크스페이스는 책임을 명시한 28개 크레이트로 구성됩니다. `lattice-engine`은 네이티브 모델 실행, `lattice-backends`는 모델 수명 주기와 라우팅, `lattice-harness`는 정책에 따른 실행 조정을 담당합니다. Studio, CLI, 데스크톱과 확장은 Rust 호스트를 사용하며 Python은 선택적인 MLX 연산 워커로 유지됩니다. 모델은 명시적으로 설치하고 SHA-256을 검증해야 하며 조회 중에는 다운로드하지 않습니다.

이번 릴리스는 모든 소스 언어를 점검하고 미사용 프런트엔드 내보내기와 이전 CSS, 워커 래퍼, 편집기 쓰기 헬퍼, 사용하지 않는 벤더 번들과 Cargo 의존성을 제거합니다. 등록된 브라우저 핸들러, 운영자 벤치마크, 복구 경로와 네이티브 엔진 API는 유지합니다. 이 정리로 기존 Brain 데이터의 새 마이그레이션은 필요하지 않습니다. 업그레이드 전에 호스트를 종료하고 전체 데이터 디렉터리를 백업하며 롤백을 위해 이전 설치 파일과 백업을 보관하세요.

## 로컬 우선 보장

- 오직 사용자 PC의 `http://127.0.0.1:<port>`로만 요청을 전송합니다.
- 이 확장 내부에는 클라우드 엔드포인트, 텔레메트리, 외부 서버 호출이 **전혀** 없습니다. 소스를 검색해 보면 유일한 `fetch` 대상은 `127.0.0.1`입니다.
Chrome에서 확장 ID를 확인한 뒤 macOS 또는 Linux에서 `ltcai pair-browser EXTENSION_ID`를 실행하세요. 이 명령은 해당 ID만 허용하는 Native Messaging 호스트를 등록합니다. 저장된 포트가 없으면 확장은 시작할 때마다 `~/.ltcai/host.json`에서 루프백 포트와 설치 토큰을 읽습니다. **연결 설정 저장**을 눌러 접근을 허용하세요. 자동 검색 토큰은 브라우저 저장소에 복사하지 않습니다. 수동으로 저장한 포트가 우선합니다.

## 전송되는 데이터

활성 탭은 스크립트·스타일·SVG를 제거한 뒤 아래 JSON 형식으로 캡처됩니다.

```json
{
  "url": "https://…",
  "title": "Page title",
  "text": "readable text (≤4 MiB as UTF-8 bytes)",
  "selected_text": "current selection (optional)",
  "captured_at": "ISO-8601"
}
```

이 페이로드는 `POST /api/browser/ingest-current-tab`으로 전송되며, 네이티브 Rust 인제스트 파이프라인을 통해 `source_type=browser_tab`으로 처리됩니다(`rust/lattice-ingest/src/browser_api.rs` 참고).

## 설치 방법 (개발자 모드)

1. 로컬에서 Lattice AI를 실행하고 로그인합니다(확장은 `credentials: include`로 로컬 세션 쿠키를 재사용합니다).
2. `chrome://extensions`를 열고 **개발자 모드(Developer mode)**를 켭니다.
3. **압축해제된 확장 프로그램을 로드합니다(Load unpacked)** → `browser-extension/` 폴더를 선택합니다.
4. 툴바 아이콘을 클릭하고 포트를 확인한 뒤 **Send this page**를 누릅니다.

로컬 인제스트 요청이 30초 내에 완료되지 않으면 팝업이 요청을 중단하고 Send 버튼을 복구하여 다시 시도할 수 있게 합니다.

## 백엔드 계약

캡처를 보내기 전에 전송 대상과 페이지 주소, 본문 미리보기의 첫 500자를 확인하세요. 취소하면 업로드하지 않습니다. 사용자 지정 포트에 요청할 때마다 브라우저 권한이 유지되는지 확인합니다.

| 엔드포인트 | 소스 유형 | 비고 |
|---|---|---|
| `POST /api/browser/read-url` | `web_url` | 런타임이 공개 URL을 로컬에서 직접 가져와 텍스트를 추출합니다. |
| `POST /api/browser/ingest-current-tab` | `browser_tab` | 위 확장 페이로드를 수신하며 크기 제한 및 정제를 적용합니다. |

두 경로의 요청은 `lattice-ingest`가 받습니다. 런타임은 `lattice-ingest-pipeline`에서 캡처한 텍스트를 청크로 나눈 뒤 그래프 라이터에 전달합니다. 두 경로 모두 `pre_tool`/`post_tool` 훅을 실행하고 출처(`get_provenance(node_id)`)를 기록합니다. `rust/lattice-ingest/tests/browser_api_replay.rs`가 이 계약을 검증합니다.
