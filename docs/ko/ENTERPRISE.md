[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../ENTERPRISE.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./ENTERPRISE.md)

# Lattice AI — Enterprise 에디션

> **상태:** 오픈소스 Community 에디션은 서명된 조직 정책을 적용할 수 있습니다. 아래 기능 가운데 표에 적은 만큼을 이 정책이 맡습니다. 나머지는 구현이 없는 확장 경계입니다. 정책이 없는 컴퓨터는 이전과 똑같이 동작합니다.

Lattice AI는 **오픈 코어(open-core)** 모델을 따릅니다.

- **Community** (이 저장소, MIT 라이선스)는 단독으로도 완전하게 동작합니다. 로컬 모델, 지식 그래프, 개인(Personal) 및 조직(Organization) 워크스페이스, 역할, 스냅샷, 영속 컨텍스트, AI 파이프라인, 멀티 에이전트 워크플로우, 스킬, 감사 가능한 타임라인, 그리고 전체 v2 워크스페이스 플랫폼(Plugin SDK, Workflow Designer, Multi-Agent Runtime, Realtime Collaboration)을 모두 포함합니다.
- **Enterprise**는 확장 경계를 통해 조직 규모의 고급 거버넌스와 배포 기능을 연결하는 별도 배포 플러그인입니다. Community 빌드에는 절대 번들되지 않으며 아직 존재하지 않습니다.

Community를 일부러 제한해 Enterprise를 판매하지 않는 경계 원칙은 [EDITION_STRATEGY.md](./EDITION_STRATEGY.md)를 참고하세요.

## 작업공간 운영

에이전트 편집과 팩 파일은 승인할 때 확인된 계정과 작업공간을 다시 해석합니다. 공유 폴더에는 현재 쓰기 권한이 필요합니다. 루트가 바뀌거나 테넌트 권한을 잃으면 적용을 중단합니다. 기준 파일을 확인할 수 없는 기존 제안은 다시 생성하세요. 오프라인 수리와 업그레이드 복원 중에는 호스트를 중지한 상태로 유지하고 복구 오류가 나면 데이터 폴더와 저널, 스냅샷을 보존하세요.

## 확장 경계 (Extension Seam)

Community 빌드에는 예약된 기능 목록이 있고, 모두 꺼져 있다고 알려 줍니다. 별도 플러그인이 자신을 등록하거나 기능을 켜는 코드는 아직 없습니다. 아래 이름은 그런 플러그인이 써야 할 이름입니다.

- [`enterprise.rs`](../../rust/lattice-platform/src/adminops/admin/enterprise.rs)는 관리자 화면에 쓰는 `poc_overview`, SIEM 미리보기 `siem_export_stub`, `build_siem_export`를 만듭니다.
- [`deps.rs`](../../rust/lattice-platform/src/workspaceos/workspace/deps.rs)는 워크스페이스가 알려 주는 에디션을 만듭니다.

이 목록을 보고 동작을 바꾸는 Community 기능은 없습니다. 기능이 꺼져 있다는 이유로 막히는 것도 없습니다.

실시간 에디션 및 기능 매트릭스는 `GET /workspace/editions`에서 노출되며, 워크스페이스 요약(`GET /workspace/os` → `edition`)과 `/admin#enterprise`의 Enterprise 관리자 UI에도 표시됩니다.

Community는 또한 `GET /admin/enterprise` 및 `GET /admin/enterprise/siem-export`에 설명용 관리자 표면을 제공합니다. 이 엔드포인트는 정책·내보내기·엔벨로프 구조를 보여줍니다. 서명된 정책이 없으면 모든 기능을 비활성화로 보고하고 이벤트를 밖으로 보내지 않습니다. 정책이 있으면 정책이 쓰는 기능을 활성화로 보고합니다.

## 서명된 조직 정책

조직이 자기 키로 정책 하나에 서명해 컴퓨터에 설치하면 그 컴퓨터의 모든 계정에 적용됩니다. 허용 모델, 클라우드 모델, 외부 호스트, 역할·테넌트·메일 도메인·시간에 따른 API 경로, 감사 기록의 보존 기간과 전송 위치, 테넌트별 몫을 정합니다. 예전 정책으로 되돌릴 수 없고, 정책이 손상되면 열리는 대신 닫힙니다. 관리자가 키를 고정한 컴퓨터는 정책이 없어져도 닫힙니다. 사용법과 적용되지 않는 범위는 [OPERATIONS.md](./OPERATIONS.md#611-조직-정책-오프라인-컴퓨터-공평한-분배)에 있습니다.

## 저장소 경계 (SQLite 기본, PostgreSQL/pgvector 내보내기 대상)

`lattice-host`는 로컬 **SQLite**(`knowledge_graph.sqlite`, WAL 모드 + FTS5)를 단일 정본 런타임 저장소로 사용합니다.

- `lattice-host`에서 `LATTICEAI_STORAGE_ENGINE=postgres`를 설정하면 Postgres가 활성화된 척하면서 조용히 SQLite에 기록하는 대신 시작 시점에 fail-closed로 중단합니다.
- `POST /api/brain/storage/migrate-postgres`와 `POST /api/brain/storage/postgres/docker`는 Community에서도 스키마/행 진단과 Compose 매니페스트를 깔끔하게 준비합니다. 실시간 SQLite-to-PostgreSQL/pgvector 내보내기는 제공하지 않습니다. Python 유틸리티 `lattice_brain.storage.postgres_migration`은 15.3.0에서 `lattice_brain/`과 함께 제거되었습니다. 전체 이식용 스냅샷은 암호화된 `.latticebrain` 아카이브를 쓰세요.

## Enterprise 기능 로드맵

API는 아래 이름을 알려 줍니다. "서명된 정책" 열은 Community에서 서명된 조직 정책이 이미 맡는 범위입니다.

| 기능 | 이름 | 요약 | 서명된 정책 |
|-----------|------|---------|---------|
| 고급 SSO | `sso_advanced` | 강제 SSO, 세션 정책, SAML/OIDC 페더레이션 | — |
| IdP 프로비저닝 | `idp_provisioning` | Entra ID / Okta 사용자 및 그룹 프로비저닝 | — |
| SCIM | `scim` | SCIM 2.0 사용자/그룹 수명 주기 동기화 | — |
| 고급 RBAC/ABAC | `rbac_abac_advanced` | 기본 4개 역할을 넘어서는 사용자 지정 역할 및 속성 기반 정책 | API 경로 규칙, 사용자 지정 역할은 없음 |
| 테넌트 격리 | `tenant_isolation` | 엄격한 멀티 테넌트 데이터 격리 | 테넌트별 모델 분배와 답변 캐시, 저장소 분리는 없음 |
| 컴플라이언스 보존 | `compliance_retention` | 법적 보존(legal-hold), 보존 기간, 불변 감사 로그 | 감사 기록 보존 기간, 법적 보존은 없음 |
| SIEM 내보내기 | `siem_export` | Splunk/Sentinel 등으로의 스트리밍 감사·이벤트 내보내기 | 이벤트를 JSON으로 수집기 한 곳에 전송 |
| 프라이빗 VPC | `private_vpc` | 사설 네트워크 / 고객 VPC 배포 제어 | — |
| 에어갭 배포 | `air_gapped_deployment` | 완전 오프라인 설치 및 업데이트 채널 | 소버린 프로필과 오프라인 번들, 앱 설치는 직접 해야 함 |
| DLP 정책 | `dlp_policy` | 데이터 유출 방지(DLP) 스캔 및 강제 적용 | — |
| eDiscovery | `ediscovery` | 법적 증거 개시를 위한 검색, 보존 및 내보내기 | — |
| 관리자 정책 팩 | `admin_policy_packs` | 중앙 관리형 조직 정책 번들 | 조직마다 정책 하나 |
| 그래프 승격 검토 | `graph_promotion_review` | 지식을 승격하기 전에 조직 차원에서 검토 | — |

이 저장소에는 별도 Enterprise 플러그인의 코드나 자격 증명이 없습니다.
