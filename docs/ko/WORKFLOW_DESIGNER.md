[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../WORKFLOW_DESIGNER.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./WORKFLOW_DESIGNER.md)

# Lattice AI 워크플로 디자이너

워크플로는 타입이 있는 노드를 이은 작은 방향 그래프입니다. `trigger` 노드 하나에서 시작해 다음 노드로 넘어갑니다. 워크플로를 만들고, 검사하고, 실행하고, 살펴보고, 내보내고, 가져올 수 있습니다.

코드는 [`governance/workflow_designer`](../../rust/lattice-platform-agent/src/governance/workflow_designer)에 있습니다. `definition.rs`는 정의를 검사하고 내보내며, `durable_runs.rs`는 실행을 진행하고, `executor.rs`와 `executor_steps.rs`는 단계를 처리하고, `handlers.rs`에는 경로가 있습니다. 정의와 실행 목록은 워크스페이스 파일에 저장합니다. 내보내기 형식 버전은 `2.2.0`입니다.

## 노드 유형

| 유형 | 실행할 때 하는 일 |
| --- | --- |
| `trigger` | `next`로 넘어갑니다. 워크플로마다 정확히 하나 있습니다. |
| `tool` | 실행한 사람의 도구 정책에 따라 지정한 도구를 실행합니다. |
| `condition` | 값을 비교해 `true`나 `false` 쪽으로 갑니다. |
| `output` | `config.value`를 기록합니다. `review_queue: true`이거나 글에 "review"가 들어 있으면 워크스페이스 타임라인에도 알림을 남깁니다. |
| `agent`, `skill`, `plugin` | 실행에서 처리하지 않습니다. 단계 상태는 `manual`이 되고 실행은 `partial`로 끝납니다. 자동화는 아래 설명처럼 `agent` 노드의 프롬프트를 씁니다. |

노드에는 `id`, `type`, 선택 항목인 `name`, `config`, 다음 노드의 id를 적는 `next`가 있습니다. `null`이면 그 경로가 끝납니다.

```json
{
  "id": "n1",
  "type": "tool",
  "name": "Read the report",
  "config": { "tool": "read_file", "args": { "path": "report.md" } },
  "next": "n2"
}
```

`condition`은 `next` 대신 `branches`를 씁니다.

```json
{
  "id": "check",
  "type": "condition",
  "config": { "left": "count", "op": ">", "right": 0 },
  "branches": { "true": "notify", "false": "output" }
}
```

`left`에는 실행 입력의 이름이나 앞선 노드의 id를 적습니다. 그런 값이 없으면 `config.left_value`를 씁니다. 연산자는 `==`, `!=`, `>`, `<`, `>=`, `<=`, `contains`, 기본값인 `truthy`입니다. 코드로 실행하는 것은 없습니다. 모르는 이름이나 연산자, 비교할 수 없는 값은 `false`가 됩니다.

## 검사

다음 경우에는 상태 400과 `validation_errors` 목록으로 거부합니다.

- 노드가 없거나, id가 겹치거나, id가 없는 노드가 있음
- 트리거가 없거나 둘 이상임
- 모르는 유형의 노드가 있음
- `next`나 분기가 없는 노드를 가리킴
- 조건에 `branches`가 없음
- `brain_event` 트리거의 `owner_scope`, `source_types`, `title_contains`가 잘못됨

2.0 이전에 만들어 `steps`만 있는 워크플로는 계속 읽을 수 있습니다. 검사하거나 내보내거나 가져오려면 먼저 `nodes`를 넣으세요.

## 실행

`POST /workflows/api/definitions/{id}/run`은 `{"inputs": {...}}`를 받습니다. 응답에는 접수된 `run`, 진행 상황을 보는 `events_url`, 멈추는 `stop_url`이 있습니다.

- 정의와 입력을 실행과 함께 보관합니다. 각 단계는 실행 전과 후에 저장합니다. 끝난 단계는 완료 기록이 있어 다시 시작해도 반복하지 않습니다.
- `config`에 `"requires_approval": true`가 있는 단계는 소유자의 승인을 기다립니다.
- 도구 인자에 없는 이름은 실행 입력에서 채웁니다.
- 이미 실행한 단계로 돌아가는 경로는 그 자리에서 끝나므로 계속 맴돌지 않습니다.
- 단계가 실패하면 실행도 끝납니다.

| 상태 | 뜻 |
| --- | --- |
| `queued`, `running`, `cancelling` | 접수됨, 진행 중, 지금 단계가 끝나면 멈춤 |
| `awaiting_approval` | 소유자를 기다림 |
| `ok` | 모든 단계를 처리함 |
| `partial` | 사람이 해야 할 단계가 하나 이상 있음 |
| `failed`, `cancelled` | 단계가 실패했거나 사람이 멈춤 |
| `needs_review` | 단계의 결과나 체크포인트가 확실하지 않음 |

### 도구

`tool` 노드는 도구를 실제로 실행합니다. 호스트는 실행을 시작한 계정과 워크스페이스에 에이전트와 같은 도구 정책을 적용합니다. 거부된 도구는 단계를 실패로 만듭니다. 네이티브 실행기가 없는 도구는 상태가 `manual`입니다.

## 자동화

`"trigger": "interval"`과 60 이상의 `interval_seconds`를 쓰거나 `"trigger": "brain_event"`를 쓴 트리거는 켜 두면 사람 없이 실행됩니다. 이런 실행은 **검토할 초안만 준비합니다.** 모델이나 도구를 부르지 않습니다. `agent` 노드의 프롬프트와 이벤트를 검토 항목으로 남기고, 다음에 무엇을 할지는 사람이 정합니다. `trigger`, `agent`, `output` 외의 노드가 있는 워크플로는 저절로 실행되지 않습니다.

`brain_event`는 같은 워크스페이스에 새 내용이 저장되면 시작합니다. 이미 저장된 내용은 시작시키지 않습니다. `owner_scope`는 `self` 또는 `workspace`이고, `source_types`와 `title_contains`로 대상을 좁힙니다.

앱에는 레시피가 세 개 있습니다. 하루 요약, 주간 프로젝트 검토, 후속 작업 찾기입니다. 따로 켜지 않으면 꺼진 초안으로 설치됩니다. 다시 설치하면 이미 있는 워크플로를 돌려주고 바꾼 내용은 그대로 둡니다.

## 볼 수 있는 사람

- 개인 워크스페이스의 워크플로는 만든 계정의 것입니다. 다른 계정은 볼 수 없고, id를 알아도 열거나 바꾸거나 실행할 수 없습니다. 소유자가 기록되지 않은 워크플로는 이 컴퓨터의 모든 계정에 보입니다.
- 조직 워크스페이스에서는 구성원이 워크플로를 봅니다. 만들기, 바꾸기, 가져오기, 실행에는 쓰기 권한이 필요합니다.
- 실행의 자세한 내용은 소유자만 봅니다. 워크스페이스 관리자는 상태를 보고 취소할 수 있습니다.

## HTTP API

| 메서드 | 경로 | 용도 |
| --- | --- | --- |
| `GET` | `/workflows/api/definitions` | 목록. `?q=`로 검색 |
| `POST` | `/workflows/api/definitions` | `name`, `nodes`, `metadata`로 만들기 |
| `GET`, `PATCH` | `/workflows/api/definitions/{id}` | 하나를 읽거나 바꾸기 |
| `POST` | `/workflows/api/validate` | 저장하지 않고 검사: `{"ok": true, "errors": []}` |
| `POST` | `/workflows/api/definitions/{id}/run` | 실행 시작 |
| `GET` | `/workflows/api/definitions/{id}/runs` | 한 워크플로의 실행. `?limit=`는 1~300, 생략하면 50 |
| `GET` | `/workflows/api/runs` | 워크스페이스의 실행. 제한은 같음 |
| `GET` | `/workflows/api/runs/{run_id}/replay` | 단계별로 있었던 일 |
| `GET` | `/workflows/api/runs/{run_id}/stream` | 진행 상황(server-sent events) |
| `GET` | `/workflows/api/runs/{run_id}/inspect`, `/trace`, `/proof` | 실행 상세, 내보내기, 증명 |
| `POST` | `/workflows/api/runs/{run_id}/stop`, `/resume` | 멈추거나 이어 가기 |
| `POST` | `/workflows/api/runs/{run_id}/steps/{step_id}/approve`, `/retry` | 단계 하나를 승인하거나 다시 시도 |
| `GET` | `/workflows/api/triggers` | 켜진 자동화와 다음 시각 |
| `GET` | `/workflows/api/automation/recipes` | 레시피 목록 |
| `POST` | `/workflows/api/automation/recipes/{recipe_id}` | 레시피 설치. `{"enabled": true}`면 켬 |
| `GET` | `/workflows/api/export/{id}` | 정의를 JSON으로 내보내기 |
| `POST` | `/workflows/api/import` | `{"data": {...}}`로 워크플로 만들기 |

`GET /workflows`는 앱의 화면을 엽니다. 내보낸 파일에는 `lattice_workflow_export`, `name`, `nodes`, `metadata`가 있고 실행 기록과 워크스페이스는 없습니다. 가져온 워크플로는 새 id를 받고 `metadata.imported`가 `true`입니다.

## 워크플로 실행 상세

Act의 최근 실행 내역과 워크플로별 실행 기록에서 실행 상세를 볼 수 있습니다. 새 워크플로 실행은 시작할 때 사용한 정의와 입력을 보관하고, 실행 ID 아래에 단계별 체크포인트를 저장합니다. 완료 기록이 있으면 복구 시 해당 단계의 결과를 다시 사용합니다. 변경 작업이 진행 중이었고 완료 기록이 남지 않았다면 실행을 검토해야 합니다.

실행 소유자는 현재 단계의 일회용 승인 토큰을 발급받아 승인할 수 있습니다. 안전하게 반복할 수 있는 실패 단계는 최대 세 번 수동으로 재시도할 수 있습니다. 워크스페이스 관리자는 해당 워크스페이스의 실행을 조회하거나 내보내거나 취소할 수 있습니다. 취소하면 진행 중인 단계가 일관된 상태에 도달한 뒤 후속 단계를 실행하지 않습니다. 소유자가 기록된 이전 실행은 읽기 전용으로 볼 수 있습니다.

`GET /workflows/api/runs/{run_id}/inspect`는 현재 실행의 상세 정보를 반환하고, `GET /workflows/api/runs/{run_id}/trace`는 `lattice.workflow.trace.v2` 형식으로 실행 기록을 내보냅니다. 기록에는 단계 상태, 실행 시간, 시도 및 완료 기록 수, 조회 권한이 있는 Brain 참조가 포함됩니다.

## 다른 에이전트에게 실행 넘기기

시작 대기, 실패, 승인 대기 상태인 실행은 등록된 다른 에이전트에게 넘길 수 있습니다. 실행 소유자가 실행 상세 화면에서 넘기거나, 에이전트가 소유자의 세션으로 HTTP를 호출합니다.

| 메서드 | 경로 | 본문 | 결과 |
| --- | --- | --- | --- |
| `POST` | `/workflows/api/runs/{run_id}/handoff` | `{"to_agent": "agent:executor"}` | 그 에이전트에게 주는 `lattice.workflow.handoff.v1` 체크포인트 |
| `POST` | `/workflows/api/handoffs/accept` | `{"agent": "agent:executor", "handoff": {...}}` | 끝난 단계와 남은 단계. 시작 대기 중이던 실행은 이어집니다 |

체크섬은 체크포인트가 손상되지 않았다는 것만 보여 줍니다. 누가 썼는지는 알 수 없으므로 받는 쪽은 모든 내용을 실행 기록과 대조합니다. 거부하면 상태 409와 `code`를 돌려줍니다.

- `tampered`: 체크섬이 맞지 않습니다.
- `incomplete`: 끝난 단계가 빠졌습니다. `steps`에 이름이 있습니다.
- `diverged`: 실행에 영수증이 없는 단계를 끝났다고 적었습니다.
- `forged`: 그 밖의 내용이 기록과 다릅니다.
- `not_issued`: 이 실행이 준 체크포인트가 아니거나 더 새것이 있습니다.
- `already_accepted`, `wrong_receiver`, `wrong_workflow`, `wrong_schema`: 이미 썼거나 다른 곳의 체크포인트입니다.
- `agent_unfit`: 계획, 조사, 검토 에이전트는 읽기만 할 수 있어 무언가를 바꾸는 단계를 맡을 수 없습니다.

실행을 받는다고 승인되는 것은 없습니다. 승인이 필요한 단계는 계속 소유자를 기다립니다.
