[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../../rust/lattice-platform/ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./lattice-platform-ARCHITECTURE.md)

# lattice-platform

41개 크레이트 워크스페이스에서 이 L3 크레이트는 에이전트가 필요 없는 라우트, 지식 교환, 영속 상태를 담당합니다. 호스트는 에이전트 커널을 로드하지 않고 라우터를 직접 마운트합니다. 에이전트 실행이 필요한 핸들러는 [lattice-platform-agent](./lattice-platform-agent-ARCHITECTURE.md)에 둡니다.

## 라우트와 신뢰 경계

- `shell`은 SPA와 리디렉션을 제공합니다. `workspaceos`는 초대, 권한, 기능, 세션, 실시간 업데이트를 담당합니다. 작업 공간 데이터에 접근하기 전에 구성원 자격을 확인합니다.
- `adminops`는 관리, 보안, 지표를 제공합니다. 조직 정책은 `lattice_auth::org_policy`, 감사 기록은 `lattice_auth::audit::append_audit_event`를 사용합니다.
- `modelops`는 모델 카탈로그와 설정을 담당합니다. `lattice-sys`로 호스트 기능과 데이터 볼륨 지문을 읽습니다. 패키지 탐색과 연결 검사는 카탈로그가 담당합니다.
- `portability`, `network`, `network_boundary`, `multimodal`, `voice`는 아카이브, 공유, 미디어를 처리합니다. 경계 검사는 `network_boundary_guard`에 둡니다. 공유 전에 조직 정책을 적용하고 가져오기는 검토 대기열에 넣습니다. 승인된 그래프 변경은 `lattice-knowledge`의 단일 GraphWriter로 처리합니다. 데이터베이스 복원 후 호스트 캐시 무효화 훅을 호출합니다.

## 공유 상태

`workspace::store::WorkspaceOsStore`가 `workspace_os.json` 쓰기를 담당합니다. 동시 요청이 구성원 변경을 덮어쓰지 않도록 `review_queue::GovernanceState`에 같은 Arc를 전달합니다. 검토 원장과 HTTP 도우미는 `review_queue`에, 에이전트가 필요한 검토 핸들러는 L4에 둡니다. `device_identity`와 `storage_status`는 장치 식별과 백업 상태 검사를 제공합니다.

모듈은 `lattice_platform`에서 직접 가져옵니다. 기존 라우트, 아카이브 형식, 키와 사이드카 위치는 마이그레이션이 필요 없습니다. `rust/`에서 `cargo nextest run -p lattice-platform -p lattice-platform-agent -p lattice-host`로 양쪽 경계를 검증합니다.
