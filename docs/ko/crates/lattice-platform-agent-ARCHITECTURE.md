[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../../../rust/lattice-platform-agent/ARCHITECTURE.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./lattice-platform-agent-ARCHITECTURE.md)

# lattice-platform-agent

39개 크레이트 워크스페이스에서 이 L4 크레이트는 호스트에 에이전트 작업을 제공합니다. L3 [플랫폼](./lattice-platform-ARCHITECTURE.md)의 상태와 [에이전트 커널](./lattice-agent-ARCHITECTURE.md)의 실행 정책을 사용합니다.

## 거버넌스

`governance`는 자동화, 훅, 워크플로 설계기, 변경 제안과 검토 핸들러를 담당합니다. 공유 `lattice_platform::review_queue::GovernanceState`를 주입합니다. 구성원 정보, 검토 원장과 작업 공간 기록기는 L3에 둡니다. 기존 파일 변경에는 기준 SHA를 기록하고 승인 전에 기준이 바뀌면 HTTP 409를 반환합니다. 인증, 제안과 감사 이벤트는 `lattice_auth`를 사용합니다.

`taught_tasks`는 불러온 모델에게 가르친 업무의 규칙을 묻습니다. 답은 `lattice_knowledge::task_spec::suggest`가 걸러내고, 제안을 채택하는 것은 소유자만 할 수 있습니다. `lattice_knowledge::task_spec::guard`는 판을 저장할 때와 활성화할 때 두 번, 문서에서 온 지시문을 거절합니다.

## 도구

`toolsurface`는 MCP, HTTP 도구, 플러그인, 마켓플레이스, 에이전트, 에이전트 레지스트리와 컴퓨터 제어를 담당합니다. HTTP 도구는 `tools::governance_for`에서 분류합니다. 에이전트의 MCP 요청은 `toolsurface::mcp::dispatch_for_agent`를 거쳐 `POST /mcp`와 같은 거버넌스를 적용합니다. 네이티브 도구 정책과 실행은 커널이 담당합니다. 파일 쓰기는 에이전트 샌드박스 Workspace를, 포인터 동작은 호스트 액추에이터를 사용합니다.

각 라우트 그룹을 `MOUNTED`에 선언하고 라우터를 제공한 뒤 호스트 제품 게이트웨이에 등록합니다. 호스트 테스트에서 중복 마운트를 확인합니다. 페이지 리디렉션은 L3 셸에 둡니다. 인증이 필요한 플러그인 SDK는 플러그인에서 관리합니다. 기존 HTTP 경로와 저장된 검토 항목은 마이그레이션이 필요 없습니다.

`governance::learned_procedures`는 끝난 실행을 사람과 작업 공간별로 내구성 워크플로 데이터베이스(`learned_runs`, `learned_procedures`)에 보관하고, 초안을 그 사람의 검토함에 한 번만 올립니다. 본인이 승인하고, 식별자가 내용과 일치하고, 시험을 통과할 때만 사용합니다. 두 표는 그 데이터베이스의 백업에 함께 들어갑니다.
