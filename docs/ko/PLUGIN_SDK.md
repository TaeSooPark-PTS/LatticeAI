[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../PLUGIN_SDK.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./PLUGIN_SDK.md)

# Lattice AI 플러그인 SDK

플러그인은 `plugin.json` 매니페스트가 든 디렉터리입니다. 매니페스트에는 플러그인 이름, 요청하는 권한, 제공하는 항목을 적습니다. 호스트는 매니페스트를 읽어 검사하고 목록으로 보여 줍니다.

> **호스트는 플러그인을 실행하지 않습니다.** `POST /plugins/install`은 모든 플러그인을 상태 400으로 거부하고, `POST /plugins/execute`는 501 `unsupported`로 답합니다. 코드로 기능을 추가하려면 **팩**을 만드세요. 팩은 서명되어 있고 샌드박스에서 실행되며, 관리자가 권한에 동의한 뒤에만 시작합니다. 자세한 내용은 [PACKS.md](../../plugins/PACKS.md)에 있습니다.

코드는 [`plugins.rs`](../../rust/lattice-platform-agent/src/toolsurface/plugins.rs)에 있습니다. SDK 버전은 `2.2.0`이며 앱 버전과 별개입니다.

## 플러그인을 찾는 위치

호스트는 `LATTICEAI_PLUGINS_DIR`에서 `<디렉터리>/<플러그인>/plugin.json`을 찾습니다. 이 변수가 없으면 데이터 디렉터리 안의 `plugins`를 봅니다. 요청할 때마다 다시 읽으므로 새 매니페스트는 재시작하지 않아도 보입니다.

## `plugin.json` 매니페스트

| 필드 | 타입 | 필수 | 설명 |
| --- | --- | --- | --- |
| `id` | string | 예 | 영문 소문자, 숫자, `-`, `_`로 된 2~64자. 첫 글자는 영문 소문자나 숫자입니다. 디렉터리도 같은 이름을 쓰세요. |
| `name` | string | 아니요 | 사람에게 보이는 이름. 없으면 `id`를 씁니다. |
| `version` | string | 예 | `1.0.0` 같은 시맨틱 버전. |
| `description`, `author`, `homepage` | string | 아니요 | 목록에 보입니다. |
| `lattice_version` | string | 아니요 | 필요한 가장 낮은 SDK 버전. `"2.2.0"` 또는 `">=2.2.0"`. 비어 있으면 제한이 없습니다. |
| `permissions` | string[] | 아니요 | 아래 목록에 있는 이름. 모르는 이름이 있으면 매니페스트가 무효입니다. |
| `provides` | object | 아니요 | `skills`, `tools`, `workflows`, `actions`에 적는 이름 목록. 다른 키가 있으면 매니페스트가 무효입니다. |
| `entrypoint` | string | 아니요 | 예약된 필드. 읽는 곳이 없습니다. |

```json
{
  "id": "hello-world",
  "name": "Hello World",
  "version": "1.0.0",
  "description": "Bundles a skill, a workflow template and a greet action.",
  "author": "Lattice AI",
  "lattice_version": "2.0.0",
  "permissions": ["read_workspace", "run_skills"],
  "provides": {
    "skills": ["hello_skill"],
    "workflows": ["hello-workflow"],
    "actions": ["greet"]
  }
}
```

잘못된 곳이 하나라도 있으면 매니페스트 전체가 무효입니다. 목록의 `invalid`에 찾은 오류가 모두 나옵니다.

### 권한

| 권한 | 플러그인이 필요하다고 밝히는 것 |
| --- | --- |
| `read_workspace` | 워크스페이스 읽기 |
| `write_workspace` | 워크스페이스 변경 |
| `read_graph` | 지식 그래프 읽기 |
| `write_graph` | 지식 그래프 쓰기 |
| `run_tools` | 도구 호출 |
| `run_skills` | 스킬 호출 |
| `run_workflows` | 워크플로 실행 |
| `run_agents` | 에이전트 실행 |
| `network` | 외부 네트워크 연결 |
| `manage_memory` | 오래 남는 기억 읽기와 쓰기 |

이 이름은 선언일 뿐입니다. 플러그인 코드가 실행되지 않으므로 실제로 주어지는 권한은 없습니다.

### 버전 호환성

메이저 버전이 같고 호스트의 SDK 버전이 `lattice_version`보다 낮지 않아야 합니다. SDK `2.2.0`에서는 다음과 같습니다.

| `lattice_version` | 호환 |
| --- | --- |
| 비어 있음, `2.0.0`, `>=2.0.0`, `2.2.0` | 예 |
| `2.3.0` | 아니요, 호스트가 더 오래됨 |
| `1.0.0`, `3.0.0` | 아니요, 메이저 버전이 다름 |

호환되지 않는 플러그인은 무효로 처리합니다.

## HTTP API

로그인이 켜져 있으면 모든 경로에 로그인한 사용자가 필요합니다. *관리자*로 표시한 경로에는 관리자가 필요합니다.

| 메서드 | 경로 | 결과 |
| --- | --- | --- |
| `GET` | `/plugins/registry` | `sdk_version`, 쓸 수 있는 `permissions`와 `provides`, 유효한 `plugins`와 상태, 무효인 `invalid`, `plugins_dir`, `total` |
| `GET` | `/plugins/registry/{plugin_id}` | 매니페스트와 저장된 상태. 그 이름의 유효한 플러그인이 없으면 404 |
| `POST` | `/plugins/validate` | `{"manifest": {...}}`를 저장하지 않고 검사. `ok`, `errors`, `manifest`를 돌려줌 |
| `POST` | `/plugins/enable`, `/plugins/disable` | *관리자.* `{"plugin_id": "..."}`의 상태를 저장 |
| `POST` | `/plugins/uninstall` | *관리자.* 설치와 활성화 상태를 해제. 파일은 그대로 둠 |
| `POST` | `/plugins/install` | *관리자.* 항상 400으로 거부 |
| `POST` | `/plugins/execute` | 항상 501 `unsupported` |
| `GET` | `/plugins/sdk` | `/app#/marketplace`로 이동 |

상태는 워크스페이스 파일의 `plugin_registry`에 있습니다. 플러그인을 켜도 이 상태만 바뀝니다.

## 저장소에 있는 예제

- [`plugins/hello-world`](../../plugins/hello-world/plugin.json): 스킬, 워크플로 템플릿, 액션의 이름을 적은 예입니다.
- [`plugins/git-insights`](../../plugins/git-insights/plugin.json): 읽기 전용 git 도구의 이름을 적고 `lattice_version`에 `>=`를 쓴 예입니다.

## 확인 순서

1. `<플러그인 디렉터리>/<id>/plugin.json`에 `id`와 `version`을 적습니다.
2. 필요한 권한만 적습니다.
3. `POST /plugins/validate`로 검사합니다.
4. `/plugins/registry`의 `plugins`에 나오는지 봅니다.
5. 코드가 필요하면 [팩](../../plugins/PACKS.md)을 만듭니다.
