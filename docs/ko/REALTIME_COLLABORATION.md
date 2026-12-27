[![English](https://img.shields.io/badge/English-Switch-475569?style=flat-square)](../REALTIME_COLLABORATION.md) [![한국어](https://img.shields.io/badge/한국어-현재_언어-2563eb?style=flat-square)](./REALTIME_COLLABORATION.md)

# Lattice AI 실시간 협업

지금 누가 워크스페이스를 열어 두었는지 보여 주는 기능입니다. 호스트는 접속한 클라이언트 목록과 짧은 이벤트 피드를 두고, 새 이벤트를 server-sent events(SSE)나 WebSocket으로 보냅니다.

코드는 [`RealtimeBus`](../../rust/lattice-platform/src/workspaceos/realtime.rs)와 [`realtime_ws.rs`](../../rust/lattice-platform/src/workspaceos/realtime_ws.rs)에 있습니다. API가 알려 주는 버전은 `2.2.0`입니다.

**보내는 내용.** 피드에는 `presence` 이벤트인 `join`과 `leave`가 들어갑니다. 실행, 워크플로, 그래프 변경은 들어가지 않습니다. 이런 내용은 워크스페이스 타임라인, [WORKFLOW_DESIGNER.md](WORKFLOW_DESIGNER.md)의 실행 경로, `/workspace/time-machine`에서 읽으세요.

## 볼 수 있는 사람

- 로그인한 사용자는 개인 워크스페이스를 따라가고, 요청에서 조직 워크스페이스를 지정하면 그곳도 따라갑니다. `?workspace_id=`나 `x-workspace-id` 헤더로 지정합니다. 구성원이 아닌 워크스페이스는 403 `workspace_access_denied`로 거부합니다.
- 이 컴퓨터의 모든 계정은 같은 개인 워크스페이스를 씁니다. 그 안에서는 자기 접속 상태와 자기 이벤트만 보입니다. 조직 워크스페이스에서는 구성원끼리 서로 보입니다.
- 워크스페이스가 없는 이벤트는 개인 워크스페이스의 이벤트로 봅니다.
- 로그인을 끄면 사용자가 한 명이며 모두 보입니다.

## 이벤트

```json
{
  "seq": 42,
  "received_at": "2026-12-27T10:15:30Z",
  "area": "presence",
  "event_type": "join",
  "workspace_id": "org-marketing",
  "payload": { "user": "you@example.com", "client_id": "Hk3p" },
  "contract": { "id": "rt:42", "schema_version": "realtime-event-contract/v1" }
}
```

`seq`는 이벤트마다 1씩 커집니다. `contract`에는 같은 이벤트가 에이전트 실행과 같은 형식으로 들어 있으며, 위 예에는 필드 두 개만 적었습니다.

## API

로그인이 켜져 있으면 모든 경로에 로그인한 사용자가 필요합니다.

| 메서드 | 경로 | 결과 |
| --- | --- | --- |
| `GET` | `/realtime/stream` | 최근 이벤트 10개를 새것부터 보내고 끝남 |
| `GET` | `/realtime/stream?live=1` | 최근 이벤트 10개를 오래된 것부터 보낸 뒤 새 이벤트를 계속 보냄. `max_events`를 주면 새 이벤트를 그만큼 보내고 끝남 |
| `GET` | `/realtime/ws` | 같은 내용을 WebSocket으로 보냄 |
| `GET` | `/realtime/feed` | 새것부터 적은 `events`, 그 `contracts`, `stats`. `limit`은 생략하면 50, 최대 200 |
| `GET` | `/realtime/presence` | 접속한 클라이언트와 `stats` |
| `POST` | `/realtime/presence/join` | 접속 표시. 본문의 `client_id`와 `workspace_id`는 모두 선택 항목 |
| `POST` | `/realtime/presence/leave` | `client_id`로 지정한 클라이언트를 목록에서 뺌 |
| `GET` | `/activity` | 앱의 활동 화면을 엶 |

`/api/realtime/stream`과 `/api/realtime/ws`는 같은 경로의 다른 이름입니다.

클라이언트 id는 그 id로 접속한 계정의 것입니다. 다른 계정이 쓰면 403을 받습니다. `stats`에는 `version`, `subscribers`, `presence`, `feed_size`, `transport`가 있습니다. 개수는 호스트 전체를 센 값입니다.

### 연결 유지

- SSE는 15초마다 주석 `: keepalive`를 보냅니다. 주석은 `onmessage`에 오지 않습니다.
- WebSocket은 20초마다 ping을 보내고, 글자 `ping`을 받으면 `{"type":"pong"}`으로 답합니다.
- 다시 연결한 WebSocket 클라이언트는 마지막으로 본 `seq`를 `last-event-id` 헤더나 `?last_event_id=`로 보낼 수 있습니다. 그러면 그 뒤의 이벤트 가운데 피드에 남아 있는 것을 받습니다.

### 예제

```javascript
const clientId = crypto.randomUUID();
await fetch("/realtime/presence/join", {
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ client_id: clientId, workspace_id: "org-marketing" }),
});

const source = new EventSource("/realtime/stream?live=1&workspace_id=org-marketing");
source.onmessage = (message) => {
  const event = JSON.parse(message.data);
  console.log(event.seq, event.area, event.event_type, event.payload);
};
```

## 한계

- 피드는 이벤트 200개를 보관합니다. 256개 넘게 뒤처진 클라이언트는 가장 오래된 것을 놓칩니다. 느린 클라이언트 때문에 다른 클라이언트가 기다리지는 않습니다.
- 피드와 접속 목록은 메모리에 있어 다시 시작하면 비워집니다. `leave` 없이 사라진 클라이언트는 그때까지 목록에 남습니다.
- 호스트 프로세스마다 피드가 따로 있습니다. 여러 호스트가 함께 쓰지 않습니다.
