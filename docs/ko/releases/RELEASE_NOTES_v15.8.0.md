[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../releases/RELEASE_NOTES_v15.8.0.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./RELEASE_NOTES_v15.8.0.md)

# Lattice AI v15.8.0 — Verified Runtime & Studio

Studio에서 진단 보고서를 내려받아 캐시 통계와 민감 정보를 가린 최근 로그를 확인할 수 있습니다. 공유 전에 내용을 검토하세요. HNSW는 그래프별 잠금과 증분 갱신을 사용합니다.

처음 열 때 SQLite 트랜잭션에서 기존 상태를 `workspace_fields`와 `workspace_entries`로 분리합니다. `workspace_os_state` 뷰에서 기존 읽기와 쓰기를 지원합니다. 이전 행은 `workspace_os_legacy`에 남습니다. 업그레이드 전에 백업하고 이전 버전으로 돌아갈 때 해당 백업을 복원하세요.

Chrome에서 확장 ID를 확인한 뒤 macOS 또는 Linux에서 `ltcai pair-browser EXTENSION_ID`를 실행하세요. 이 명령은 해당 ID만 허용하는 Native Messaging 호스트를 등록합니다. 저장된 포트가 없으면 확장은 시작할 때마다 `~/.ltcai/host.json`에서 루프백 포트와 설치 토큰을 읽습니다. **연결 설정 저장**을 눌러 접근을 허용하세요. 자동 검색 토큰은 브라우저 저장소에 복사하지 않습니다. 수동으로 저장한 포트가 우선합니다.

설치 파일을 열기 전에 공식 릴리스의 SHA-256과 비교하세요. 서명이 없거나 임시 서명된 빌드를 신뢰할 때만 macOS Gatekeeper의 시스템 설정 → 개인정보 보호 및 보안 → 그래도 열기 또는 Windows SmartScreen의 추가 정보 → 실행을 사용하세요. 조직 정책이 차단하면 관리자에게 문의하세요.

저장소에서 `npm ci`를 실행하면 Rust 계약 조각에서 OpenAPI 명세와 타입을 만듭니다. 계약을 수정한 뒤 `npm run frontend:openapi`를 실행하세요. 패키징과 화면 검사 전에 `npm run build:assets`를 실행합니다. 생성 파일은 커밋하지 않습니다.
