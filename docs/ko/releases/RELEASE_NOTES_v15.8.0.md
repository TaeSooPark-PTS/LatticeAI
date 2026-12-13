[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.8.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.8.0.md)

# Lattice AI v15.8.0 — Verified Runtime & Studio

Studio에서 진단 보고서를 내려받아 캐시 통계와 민감 정보를 가린 최근 로그를 확인할 수 있습니다. 공유 전에 내용을 검토하세요. HNSW는 그래프별 잠금과 증분 갱신을 사용합니다.

처음 열 때 SQLite 트랜잭션에서 기존 상태를 `workspace_fields`와 `workspace_entries`로 분리합니다. `workspace_os_state` 뷰에서 기존 읽기와 쓰기를 지원합니다. 이전 행은 `workspace_os_legacy`에 남습니다. 업그레이드 전에 백업하고 이전 버전으로 돌아갈 때 해당 백업을 복원하세요.

Chrome에서 확장 ID를 확인한 뒤 macOS 또는 Linux에서 `ltcai pair-browser EXTENSION_ID`를 실행하세요. 이 명령은 해당 ID만 허용하는 Native Messaging 호스트를 등록합니다. 저장된 포트가 없으면 확장은 시작할 때마다 `~/.ltcai/host.json`에서 루프백 포트와 설치 토큰을 읽습니다. **연결 설정 저장**을 눌러 접근을 허용하세요. 자동 검색 토큰은 브라우저 저장소에 복사하지 않습니다. 수동으로 저장한 포트가 우선합니다.

설치 파일을 열기 전에 공식 릴리스의 SHA-256과 비교하세요. 서명이 없거나 임시 서명된 빌드를 신뢰할 때만 macOS Gatekeeper의 시스템 설정 → 개인정보 보호 및 보안 → 그래도 열기 또는 Windows SmartScreen의 추가 정보 → 실행을 사용하세요. 조직 정책이 차단하면 관리자에게 문의하세요.

저장소에서 `npm ci`를 실행하면 Rust 계약 조각에서 OpenAPI 명세와 타입을 만듭니다. 계약을 수정한 뒤 `npm run frontend:openapi`를 실행하세요. 패키징과 화면 검사 전에 `npm run build:assets`를 실행합니다. 생성 파일은 커밋하지 않습니다.

사용자, 세션, 초대, 권한, 훅, 에이전트, MCP, SSO, VPC 및 퍼널 상태는 비공개 `local_state.sqlite`의 버전별 행에 저장됩니다. 기존 JSON은 최초 읽기에서 가져오고 쓰기 시 호환용 복사본을 유지합니다. 세션 토큰은 해시 처리 후 저장합니다. 이 데이터베이스에는 인증 정보가 있어 공유용 Brain 내보내기에 포함하지 않습니다. 복구하려면 호스트를 종료한 뒤 데이터 디렉터리 전체를 백업하고 함께 복원하세요.

멀티 에이전트 실행 시 목표와 함께 참조 문구를 입력합니다. 실행 모델에 이 문구가 전달됩니다. 검증자가 인용한 빌더 답변의 모든 주장을 로컬 근거 엔진이 확인해야 출처 배지가 표시됩니다. 참조 문구의 진위는 사용자가 확인해야 합니다. 근거가 없거나 숫자가 다르면 검토가 필요합니다.

승인 카드에서 입력 단가를 지정하면 계획 텍스트의 예상 비용과 도구 단계 수가 표시됩니다. 실행 상세에서 같은 실행의 trace.v2 파일을 선택하면 현재 체크포인트와 상태, 시도 횟수 및 영수증 수를 비교합니다. 재생 중 도구를 실행하지 않습니다. 설정에서 네트워크 접근 범위를 확인하고 워크스페이스별 전송 모드를 선택할 수 있습니다. 클라우드를 허용한 대화에서는 전송 전에 문맥을 미리 볼 수 있습니다.

한국어 인쇄물에는 [PP-OCRv5 인식 모델](https://huggingface.co/monkt/paddleocr-onnx/tree/7b02d0a30a07ba2b92ad1ff5a8941ae2c633de65/languages/korean)을 사용합니다. 호스트에 포함된 모델과 사전의 SHA-256을 확인하고 로컬에서 실행합니다. 가로쓰기 PNG와 JPEG 업로드 및 페이지당 JPEG가 하나인 스캔 PDF를 최대 8페이지까지 처리합니다. 페이지별 최대 64줄이며 복잡한 레이아웃이나 인식 신뢰도가 낮은 페이지는 직접 확인하세요.

선택 영역 설명 명령은 파일 이름과 선택한 코드를 인증된 `/agents/api/code/outline`에 보냅니다. Rust 문법 분석기가 반환한 행 범위에 맞춰 대화 모델에 인라인 인용을 요청합니다. 모델이 제시한 행 번호를 원문과 대조하세요.
