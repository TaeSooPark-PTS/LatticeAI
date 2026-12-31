[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../architecture.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](architecture-overview.md)

# Lattice AI 하위 시스템

자료 수집 화면과 Brain 화면은 먼저 폴더 접근 토큰을 요청합니다. 앱 안에서 선택한 경로와 향후 변경 사항을 자동으로 가져온다는 안내를 볼 수 있습니다. 사용자가 ‘허용하고 연결’을 눌러야 토큰을 승인합니다. 취소하거나 작업공간을 바꾸면 요청을 폐기합니다.

폴더 가져오기는 헤더에서 선택한 작업공간과 인증된 소유자를 따릅니다. 같은 범위에서 변경되지 않은 파일만 건너뜁니다. POST /api/ingestion/interop의 Git 소스에서 max_commits는 1~1,000이며 기본값은 100입니다. 업로드는 쓰기 작업이 끝날 때까지 사용자 전용 임시 파일을 사용합니다. 프로세스를 강제로 종료하면 운영체제의 임시 폴더에 파일이 남을 수 있습니다.

POST /chat의 비스트리밍 생성이 실패하면 HTTP 502를 반환합니다. 오류 사유는 error와 detail, 부분 답변은 response, 기록 번호는 trace_id에 있습니다. 스트리밍 채팅에서 오류 프레임을 받거나 [DONE] 없이 종료되면 미완성 답변입니다. 모델 준비가 끝나면 done 또는 complete 이벤트가 옵니다. 모델의 안내 문구 없이 준비에 실패하면 기본 안내를 표시하고 통신 오류가 있으면 원인도 함께 보여 줍니다.

문서 작성에도 같은 오류 응답을 적용합니다. 대화 기록에는 `[stream_error]`와 원인을 남기고, 후속 요청에는 마지막으로 완성된 초안을 사용합니다. 파일을 만들다가 응답이 끊기면 형식 검사나 복구 전에 해당 내용을 버리고 한 번 더 시도합니다. 두 번 모두 실패하면 비스트리밍 단일 파일 요청에 HTTP 400을 반환하고 파일을 쓰지 않습니다.

하이브리드 채팅에서는 공급자의 완료 신호를 확인합니다. Anthropic은 `message_stop`을 보내고 Gemini는 비어 있지 않은 `finishReason`을 보냅니다. Gemini에서 같은 이벤트에 담긴 마지막 글도 전달합니다. 응답이 중단되면 지식 제안을 만들지 않습니다.

현재 릴리스: **16.2.0 — Trusted Local Workspace**.

시스템 다이어그램과 코드 위치는 [아키텍처](ARCHITECTURE.md)에 있습니다.

그래프가 저장되는 방식은 [그래프 스키마](kg-schema.md)에서 확인할 수 있습니다.
권한과 모델의 세부 동작은 [신뢰 모델](TRUST_MODEL.md)과 [모델 설정](MODEL_POLICY.md)을 참고하세요.

## 백업 검증과 작업공간 삭제

backup verify 명령은 지정한 파일이나 가장 최근 백업을 검사합니다. 일반 ZIP에서는 항목 목록, 첨부 파일 수, DB의 SHA-256과 SQLite 무결성을 확인합니다. 일반 ZIP에는 서명이 없어 signature_verified 값은 false입니다. 암호화된 아카이브는 서명도 확인합니다.

교체 복원은 변경 전에 그래프와 대상 보조 DB를 모두 백업합니다. 보조 DB 적용 중 오류가 나면 보조 DB와 그래프, 첨부 파일을 되돌립니다. 되돌리기까지 실패하면 오류에 표시된 백업 경로를 보관하세요. 전원이 끊기면 복구가 중단될 수 있습니다.

작업공간을 삭제하면 해당 기억의 거절 키도 삭제합니다. 다른 거절 기록이 같은 키를 쓰면 유지합니다. 원본 기억이 이미 없어진 과거 기록은 어느 작업공간의 키인지 판별할 수 없습니다.

## 네이티브 하네스와 모델 경계

`lattice-harness-api`는 공용 계약을 제공하고 `lattice-harness`가 실행을 조율합니다. `lattice-backends`는 모델 연결, `lattice-rag`는 검색, `lattice-harness`는 메모리·평가, `lattice-sandbox`는 실행 제약, `lattice-computer`는 컴퓨터 조작, `lattice-ipc`는 역할별 통신을 담당합니다. Unix는 비공개 역할별 소켓의 피어 자격 증명을 확인하고, Windows는 소켓 파일이나 TCP 대신 호스트 내부 프레임 채널을 사용합니다. 두 방식 모두 운영체제 프로세스 분리를 뜻하지 않습니다. 코드 실행은 `lattice-harness`의 `GovernedSandbox`를 거칩니다. 플랫폼 백엔드(macOS Seatbelt, Linux bubblewrap과 seccomp-bpf, Windows Job Object와 실행별 AppContainer)가 파일 시스템·네트워크·프로세스 제한 격리를 강제하지 않으면 실행을 거부합니다(`sandbox_denied`). 자세한 내용은 [코드 샌드박스](SANDBOX.md)를 참고하세요. 내장 엔진은 상태 조회를 막지 않는 전용 잠금 아래에서 로드되며, 취소된 로드는 깔끔하게 정리됩니다. 하네스는 기본으로 켜져 있고, 한 릴리스 동안 `LATTICEAI_LEGACY_INFERENCE=1` 또는 `LATTICEAI_HARNESS=0`으로 끌 수 있습니다. `ExecContext`와 `InferenceGateway`가 단일 모델 호출 경로를 정의합니다. 하네스가 켜져 있으면 네이티브 모델 런타임의 비스트리밍과 스트리밍 생성이 모두 이 경로를 쓰며(소비자 중단 전파와 스트림 중 루프 감시 중단 포함), 로컬·OpenAI 호환·CLI 로그인 클라우드 채팅(근거 기반 RAG 답변 포함)도 `lattice-chat::ChatInference`로 이 경로를 쓰고, 이미지를 담은 MLX 요청도 이 경로를 씁니다. `/host/metrics`는 런타임과 채팅의 모델 호출을 경로별로 집계하므로(`lattice_inference_calls_total`), 관문을 건너뛴 호출은 `direct`로 드러납니다. 상태 확인, 메트릭 수집, 정적 셸 자산을 뺀 모든 HTTP 요청은 라우팅 전에 검증된 신원으로 만든 자기 `ExecContext` 안에서 처리됩니다. 실행 ID는 `x-lattice-run-id`로 돌려주고, 클라이언트가 응답을 일찍 버리면 범위가 취소됩니다. 채팅 차례는 이 범위 아래에서 돌며, `lattice_http_exec_contexts_total`이 만든 범위·예외·취소된 범위를 셉니다.

텍스트 임베딩·재랭킹과 이미지 검색 전용 이미지·텍스트 인코더는 ONNX Runtime에서 실행합니다. 검증된 모델 파일만 로드하며 모델이나 차원이 다르면 인덱스를 다시 만듭니다. 텍스트 모델이 없으면 키워드 검색은 계속 동작하고, 비전 모델이 없으면 이미지 검색은 사용 불가 상태를 반환합니다. 허용 목록에 있는 6개 Python 워커 경로는 MLX 모델 로드·실행과 상태 보고에만 쓰며 네이티브 검색을 대신하지 않습니다.
