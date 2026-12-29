[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../PERMISSION_MODE.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./PERMISSION_MODE.md)

# 권한 모드 (Permission Mode)

최신 에이전트는 자율성 다이얼(autonomy dial)을 제공합니다. LatticeAI는 fail-closed 기본값을 버리지 않으면서 동일한 개념을 도구 레지스트리와 변경 거버너에 매핑합니다.

## 적용 내용 검토

인라인 제안, 대기 제안 패널, 검토 카드에서 파일 전체를 열 수 있습니다. 미리보기를 닫으면 표시한 전체 텍스트를 화면에서 제거합니다. 서버는 확인된 기준 파일과 제안 텍스트로 미리보기를 만듭니다. 기준 정보가 없거나 파일이 변경되었거나 텍스트가 400,000바이트를 넘으면 다시 검토해야 합니다. 해시를 계산할 수 있는 보안 브라우저 환경을 사용하세요. 새 제안을 만든 후 기존 제안 종료가 실패하면 같은 카드에서 종료만 재시도하세요. 카드가 열려 있는 동안 새 제안 ID를 유지합니다.

쓰기 전에 승인 진행 상태를 저장합니다. 서로 다른 저장소 인스턴스의 검토 상태 변경은 작업공간 파일 잠금으로 직렬화합니다. 동시에 거절해도 진행 상태를 덮어쓸 수 없습니다. 적용 기록이 남아 있으면 재시도 시 파일에 다시 쓰지 않고 처리를 마칩니다. 문서 변경이나 이동 도중 중단되고 완료 기록도 없으면 파일과 대기 중인 되돌리기 제안을 먼저 확인하세요.

## 모드별 동작

| 모드 | 워크스페이스 쓰기 | 지식 읽기 | 실행 / 데스크톱 제어 | 기존 파일 변경 |
|------|------------------|-----------------|------------------------|-----------|
| **strict** (기본값) | 승인 / 제안 | 게이트 적용 | 게이트 적용 | Review Center 제안 |
| **trusted** | 자동 | 자동 | 게이트 적용 | 자동 적용 + 감사 로그 |
| **bypass** | 자동 | 자동 | 자동 (워크스페이스 범위) | 자동 적용 + 감사 로그 |

하드 서킷 브레이커는 어떤 모드에서도 항상 적용됩니다: 파괴적 위험, `rm -rf /` / `~`, 차단된 경로 접두사, 제안을 지원하지 않는 바이너리 덮어쓰기.

제안을 만들 수 있는 변경은 에이전트 커널이 선택한 모드에서 직접 적용할지 제안으로 보낼지 결정합니다. 직접 적용하는 경우 사용하지 않을 제안을 별도로 만들지 않습니다. 서킷 브레이커, 워크스페이스 경계와 도구 권한 검사는 그대로 유지합니다.

## API

```http
GET  /api/permission-mode
GET  /api/permission-mode/catalog
POST /api/permission-mode
{"mode": "trusted"}
{"mode": "bypass", "acknowledge_risk": true}
```

스코프: 선택적 `workspace_id` 쿼리/본문 또는 `X-Workspace-Id` 헤더.
워크스페이스별 설정이 사용자별 설정보다 우선하며, 둘 다 프로세스 기본값보다 우선합니다.

저장된 설정이 없으면 설정 경로는 기본값 `strict`를 사용합니다.

## UI

`PermissionModePanel`은 **설정 → 혼자 해도 되는 일**(`SystemPage` 설정 탭, 10.5.0 이전 명칭은 "에이전트 자율성")에 렌더링됩니다. 홈 화면의 `BrainQuickControls`에서도 같은 다이얼에 접근할 수 있습니다.

이 패널은 하드코딩된 목록 대신 `/api/permission-mode/catalog`가 반환하는 모드를 그대로 렌더링하므로 서버에 새 모드를 추가해도 프론트엔드 수정 없이 표시됩니다. 10.5.0부터 앱이 알고 있는 모드의 *문구*는 서버에서 그대로 가져오지 않고 `frontend/src/lib/permissionCopy.ts`가 모드 ID를 쉬운 라벨과 설명으로 매핑합니다(`strict` → 먼저 물어보기, `trusted` → 웬만하면 알아서, `bypass` → 거의 다 알아서). 두 화면 모두 이 단일 모듈을 읽으므로 같은 다이얼이 서로 다른 이름으로 불리지 않습니다. 매핑에 없는 ID만 서버의 현지화 라벨로 폴백합니다.

적용 버튼은 아래 조건이 모두 충족되기 전까지 비활성화됩니다.

* 현재와 *다른* 모드가 선택되었고,
* 카탈로그 항목에 `requires_ack`가 설정된 모드라면 위험 인지 체크박스가 체크된 경우 — 서버가 강제하는 조건과 동일하므로 UI는 거부될 것이 뻔한 요청을 보내지 않습니다.

변경에 실패하면 서버가 반환한 메시지를 그대로 보여주며, 성공하지 않은 결과를 성공으로 표시하지 않습니다.

## 범위 및 코드 지도

네이티브 설정 경로는 호스트 인증 상태로 호출자를 확인하고, 워크스페이스 설정, 사용자 설정, 기본값 순서로 읽습니다. `lattice-host`는 설정된 데이터 디렉터리로 이 경로를 연결합니다. 에이전트 커널은 실행에 적용할 모드를 별도로 결정하며 계획·실행 게이트는 그 값을 사용합니다. Python 워커에서 권한 서비스를 실행하지 않습니다.

| 모듈 | 역할 |
| --- | --- |
| `rust/lattice-agent/src/kernel/mode.rs` | 네이티브 모드 결정표 |
| `rust/lattice-agent/src/kernel/permission.rs` 및 `kernel/breaker.rs` | 순서가 정해진 승인 판단 및 모드 불변 서킷 브레이커 |
| `rust/lattice-agent/src/kernel/agentloop/{planning.rs,gates.rs}` | 실행 계획 및 도구 게이트 |
| `rust/lattice-platform/src/workspaceos/permission_mode.rs` | 설정 경로 및 `permission_mode.json` 원자적 저장 |
| `rust/lattice-platform-agent/src/toolsurface/tools/shell.rs` | 명령 디스패치 전 커널 서킷 브레이커 적용 |
| `frontend/src/components/PermissionModePanel.tsx` 및 `frontend/src/lib/permissionCopy.ts` | 설정 화면과 문구 |

## AGENTS.md 참고 사항

**strict** 모드에서는 기존 규칙이 그대로 적용됩니다: 기존 사용자 콘텐츠를 직접 수정하지 않고 제안으로 스테이징합니다. **trusted** / **bypass** 모드에서는 사용자가 자율성을 명시적으로 높였으므로 변경이 감사 로그와 함께 자동 적용되지만, 서킷 브레이커는 여전히 파괴적 시스템 작업을 차단합니다.
