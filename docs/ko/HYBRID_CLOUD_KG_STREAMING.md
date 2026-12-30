[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../HYBRID_CLOUD_KG_STREAMING.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./HYBRID_CLOUD_KG_STREAMING.md)

# 하이브리드 클라우드 + 로컬 Knowledge Graph 스트리밍

> 상태: **10.1.0에 배포됨**, **10.1.1에 인앱 제어 UI 추가**  
> 원칙: **로컬 Brain이 자산이고, 클라우드는 옵트인 워커입니다.**  
> 화면 경로: `환경설정 → 내 지식이 나가는 범위` (`frontend/src/components/NetworkBoundaryPanel.tsx`), `/api/network-boundary`, `LATTICEAI_NETWORK_MODE`.

## 목표

로컬 Knowledge Graph는 기기에 그대로 남습니다. 클라우드 LLM(및 선택적 멀티모달)은 사용자가 선택적으로 호출하는 워커입니다. 꼭 필요한 최소 관련 노드만 기기 밖으로 나가며, 스트리밍된 답변은 프로비넌스와 검토 게이트를 거쳐 로컬 Brain을 확장합니다.

## 단계별 요약

| 단계 | 브랜치 | 제공 항목 |
|-------|--------|-----------|
| 0 | `feature/hybrid-cloud-kg-streaming` | 아키텍처 및 핵심 계약 |
| 1 | `…-phase1` | 네트워크 다이얼, OpenAI 어댑터, 하이브리드 헬퍼, 기본 확장 |
| 2 | `…-phase2` | `/chat` 분기, 토큰 가드레일, 지식 추출, 미리보기 API |
| **3** | `…-phase3` | **정책, Review Queue 쓰기 경로, 멀티모달 계약, UI 패널 모듈** |

## 3단계 상세

### 하이브리드 정책 (`HybridPolicyService`)
다음 항목을 영속적으로 제어하는 다이얼을 제공합니다.
- `blocked_node_types` / `blocked_metadata_flags` (하드 서킷 브레이커와 합집합으로 적용)
- `auto_commit` (기본값 **false**)
- `allow_multimodal` (기본값 **false**)
- `min_extraction_confidence`

API:
```
GET  /api/network-boundary/policy
POST /api/network-boundary/policy
     { "auto_commit": false, "allow_multimodal": false, "blocked_node_types": ["Secret"] }
```

### Review Queue 쓰기 경로
`CloudResponseIngestor`는 다음과 같이 동작합니다.
1. `ReviewQueueService`가 연결되어 있으면 항상 `change_proposal` 검토 항목을 큐에 등록합니다.
2. `plan.auto_commit`이 `true`이고 저장소 쓰기 API가 존재할 때만 그래프에 자동 기록합니다.

사용자는 기존 Review Center에서 클라우드 응답에서 도출된 기억 확장을 승인하거나 거절합니다.

### 멀티모달 / 비디오
클라우드 멀티모달 *스트리밍* 경로는 존재하지 않습니다. 프로바이더 어댑터 형태로 작성되었던 `multimodal_streaming` 모듈은 어떤 프로바이더나 라우트에도 연결되지 않았고, 설계 초안이 실제 기능처럼 보이지 않도록 11.5.2에서 삭제되었습니다.

멀티모달 수집 자체는 로컬 기능이며 이 문서의 클라우드 경계와는 별개입니다(`lattice-ingest-pipeline/src/document_structure.rs`가 네이티브 문서 관찰을 처리하며, `allow_multimodal`은 클라우드 정책 설정입니다). 향후 클라우드 비디오 프로바이더가 도입된다면 git 이력에서 해당 모듈(`latticeai/services/multimodal_streaming.py`, 11.5.2 제거)을 복구할 수 있습니다.

### UI
`NetworkBoundaryPanel`(React) + `GET /api/network-boundary/ui-state`:
- 로컬 ↔ 클라우드 전환 (명시적 확인 포함)
- 외부로 전송될 노드의 투명성 미리보기
- 현재 정책 플래그 표시

`frontend/src/pages/System.tsx`에서 `PermissionModePanel` 옆에 마운트되어 모든 설치 환경의 설정 탭에 표시됩니다. 10.1.0에 포함되었던 단독 파일 `static/app/network-boundary-panel.js`는 아무 곳에서도 마운트하지 않았고 `npm run build:assets`가 비우는 Vite 출력 디렉터리에 있었으므로 10.1.1에서 제거되었습니다.

## 종단 간 흐름 (3단계)

```
사용자가 cloud_allowed 활성화 (UI 패널 또는 API)
    → 선택 정책: auto_commit / multimodal / 민감도 필터
사용자가 채팅 메시지 전송
    → /chat이 모드 해석
    → cloud_allowed인 경우: 최소 KG 컨텍스트 + 토큰 예산 검사
    → 클라우드 스트림 (SSE)
    → 구조화 추출 (Decision/Task/Concept)
    → Review Queue 항목 (change_proposal)
    → 정책 허용 시 선택적 auto-commit
```

## 환경 설정

```bash
export LATTICEAI_CLOUD_API_KEY=sk-...
export LATTICEAI_CLOUD_MODEL=gpt-4o-mini
export LATTICEAI_NETWORK_MODE=local_only
export LATTICEAI_CLOUD_MAX_TOKENS_PER_TURN=2500
export LATTICEAI_CLOUD_MAX_TOKENS_PER_SESSION=50000
```

## 개인정보 보호 (변하지 않는 핵심 규칙)

1. 기본값은 `local_only`
2. 클라우드 사용에는 명시적 동의 필요
3. 최소한의 압축 컨텍스트만 호스트 밖으로 전송
4. 하드 서킷 브레이커 + 사용자 민감도 필터 적용
5. 사용자가 `auto_commit`에 옵트인하지 않는 한 클라우드 유래 노드는 Review Queue 경유
6. 정책에서 명시적으로 켜지 않으면 멀티모달은 비활성화

## 완료 기준 (3단계)

- 사용자가 코드 변경 없이 민감도 필터와 자동 커밋을 설정할 수 있음
- 클라우드 기반 KG 확장이 Review Center에 실행 가능한 제안으로 표시됨
- 클라우드 모드와 정책 플래그가 모두 켜지지 않으면 멀티모달 경로가 실행되지 않음
- UI 패널이 메인 React 번들을 별도로 재빌드하지 않고도 정상 동작함

## 직접 불러온 외부 모델

호스트는 불러온 모델이 어느 기기에서 실행되는지 확인합니다. Ollama는 모델을 불러올 때와 채팅에서 직접 연결할 때 모두 이름과 `/api/tags`를 사용해 [실행 위치를 확인](TRUST_MODEL.md)합니다. 루프백 주소만으로는 실행 위치를 확인할 수 없습니다. 로컬 전용 모드에서 외부 모델을 선택하면 답변 생성 전에 HTTP 403을 반환합니다. 클라우드를 허용하면 작업공간 정책과 선택한 각 기록, 그 기록이 참조하는 원본까지 검사합니다. 정책 파일을 읽을 수 없으면 요청을 차단하고 파일이 없으면 기본 제한을 적용합니다.

외부 모델은 일반 채팅과 문서 작성에 같은 검사를 통과한 발췌문을 사용합니다. 상위 조각의 전체 본문, 이전 대화와 문서 초안, 기기에서 관찰한 내용은 보내지 않습니다. 관계 근거는 선택된 기록 사이의 연결로 제한합니다. 외부 모델을 직접 호출하는 대화에서는 로컬 답변 캐시를 사용하지 않습니다. 사용자가 요청에 직접 넣은 질문과 문맥은 선택한 모델에 전달됩니다.

모델의 문맥 크기를 알면 요청한 답변량과 256토큰 중 작은 만큼의 공간을 확보합니다. 입력이 길어 이 공간이 부족하면 스트리밍과 일반 요청 모두 생성 전에 HTTP 413을 반환합니다. 문맥 크기를 모르고 사용자가 별도 한도를 설정하지 않았다면 이전 대화와 근거를 고를 때 8,192토큰을 기준으로 삼고 요청한 답변 한도는 유지합니다.

## 클라우드 세션 사용량

설정에서 로그인한 사용자와 현재 워크스페이스의 클라우드 세션 사용량을 확인할 수 있습니다. 클라우드 문맥 미리 보기는 채팅과 같은 사용량 정보를 바탕으로 세션 한도와 질문 한도를 확인합니다. 네트워크 경계 패널에 다시 초점을 맞추거나 클라우드 채팅을 마치면 사용량이 갱신됩니다.

채팅은 지시문, 질문, 선택한 문맥의 예상 입력량을 예약합니다. HTTP 요청을 보내거나 공급자 CLI를 실행하면 입력량과 그때까지 받은 답변량을 합산합니다. 공급자가 오류를 반환하거나 사용자가 응답 도중 연결을 끊어도 받은 부분까지 계산합니다. 전송 전에 요청이 거절되면 예약을 해제합니다. 이 추정치는 공급자의 실제 청구량과 다를 수 있습니다.

## 네트워크 정책 저장

`POST /api/network-boundary` 또는 `POST /api/network-boundary/policy`에서 성공 응답을 받은 뒤에 변경 사항을 저장한 것으로 처리합니다. 위험에 동의하지 않고 클라우드 모드를 켜면 HTTP 400을 반환합니다. 설정을 읽거나 저장할 수 없으면 HTTP 500을 반환합니다. 다시 시도하기 전에 데이터 디렉터리의 접근 권한과 해당 정책 파일의 내용을 점검하세요. 읽을 수 없거나 JSON 형식이 잘못된 파일은 그대로 보존합니다.

## 사용자 선택형 CRAG 웹 검색 폴백 (16.1.3)

자동 웹 검색은 항상 꺼져 있습니다. 로컬 검색이 근거 부족으로 기권(`GroundingVerdict.should_abstain`)할 때만 호스트가 민감 정보(로컬 경로, 코드 블록, API/Bearer/JWT 토큰)를 마스킹한 검색어(`sanitize_web_search_query`)와 `policy_locked` 상태를 담은 `web_search_offer`를 첨부합니다. `local_only` 모드에서도 기권 버블에서 원클릭으로 세션 단위 웹 폴백을 켜고 검색어를 수정 실행할 수 있으며(`policy_locked`일 때만 비활성화), 입력창 근처 `웹 폴백 ON` 배지 클릭으로 즉시 `local_only`로 복귀하고 `NetworkBoundaryPanel`에서 현재 대화에만 적용 / 기본 설정으로 저장을 선택할 수 있습니다.

`allow_web_fallback: true` 실행 시 DuckDuckGo HTTP 429·CAPTCHA 응답은 `web_search_rate_limited`·`web_search_captcha` 오류로 명시 처리됩니다. 반환된 모든 제목과 스니펫은 `lattice_agent::tools::web::sanitize_untrusted_web_text`로 정제되며, 활성 로컬 warm 모델이 있으면 `rust/lattice-chat/src/pipeline/web_fallback.rs`가 신뢰할 수 없는 외부 데이터 경계 프롬프트(스니펫 내부 지시 무시, 검색 결과에 근거한 사실만 요약, `[web-N]` 인용 표기)로 10초 타임아웃 내 종합 답변을 생성합니다. 모델이 비활성이거나 호출 실패·타임아웃 시 기존 정제 목록형 답변으로 조용히 폴백합니다. 모든 웹 응답은 `source: "web"`, `memory_isolated: true`, `web_results` 메타를 유지하며 후속 턴 대화 기록과 로컬 Brain 메모리에서 완전히 격리됩니다.
