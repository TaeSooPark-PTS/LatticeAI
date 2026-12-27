[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./REALTIME_COLLABORATION.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/REALTIME_COLLABORATION.md)

# Lattice AI Realtime Collaboration

This part of the host shows who has a workspace open right now. It keeps a list of
present clients and a short feed of events, and sends new events to connected clients
over server-sent events (SSE) or a WebSocket.

The code is [`RealtimeBus`](../rust/lattice-platform/src/workspaceos/realtime.rs) and
[`realtime_ws.rs`](../rust/lattice-platform/src/workspaceos/realtime_ws.rs). The version
that the API reports is `2.2.0`.

**What is published.** The feed carries `presence` events: `join` and `leave`. Runs,
workflows and graph changes are not in it. For those, read the timeline of the workspace,
the run routes in [WORKFLOW_DESIGNER.md](WORKFLOW_DESIGNER.md), or `/workspace/time-machine`.

## Who sees what

- A signed-in caller follows the personal workspace and, when the request names one, an
  organization workspace. The name comes from `?workspace_id=` or the `x-workspace-id`
  header. A workspace of which the caller is not a member is refused with 403
  `workspace_access_denied`.
- Every account of the computer has the same personal workspace. There, an account sees
  only its own presence and its own events. In an organization workspace, members see
  each other.
- An event without a workspace counts as an event of the personal workspace.
- With sign-in turned off there is one person, who sees everything.

## Events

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

`seq` goes up by one with each event. `contract` holds the same event in the common shape
of agent runs; the example shows two of its fields.

## API

All routes need a signed-in user when sign-in is on.

| Method | Path | Result |
| --- | --- | --- |
| `GET` | `/realtime/stream` | The last 10 events, newest first, and the answer ends |
| `GET` | `/realtime/stream?live=1` | The last 10 events, oldest first, then each new one. `max_events` ends it after that many new events |
| `GET` | `/realtime/ws` | The same over a WebSocket |
| `GET` | `/realtime/feed` | `events`, newest first, their `contracts`, and `stats`. `limit` is 50 if left out and at most 200 |
| `GET` | `/realtime/presence` | The present clients and `stats` |
| `POST` | `/realtime/presence/join` | Adds the caller. Body: `client_id` and `workspace_id`, both optional |
| `POST` | `/realtime/presence/leave` | Removes the client named by `client_id` |
| `GET` | `/activity` | Opens the activity screen of the app |

`/api/realtime/stream` and `/api/realtime/ws` are other names for the same routes.

A client id belongs to the account that joined with it. Another account that uses it gets
403. `stats` has `version`, `subscribers`, `presence`, `feed_size` and `transport`. Its
counts cover the whole host.

### Staying connected

- SSE sends the comment `: keepalive` every 15 seconds. Comments do not reach
  `onmessage`.
- The WebSocket sends a ping every 20 seconds and answers the text `ping` with
  `{"type":"pong"}`.
- A WebSocket client that comes back can send the last `seq` it saw in the
  `last-event-id` header or as `?last_event_id=`, and gets the later events that are still
  in the feed.

### Example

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

## Limits

- The feed keeps 200 events. A client that falls more than 256 events behind misses the
  oldest ones. A slow client never holds up the others.
- The feed and the presence list are in memory and are empty after a restart. A client
  that disappears without `leave` stays in the list until then.
- One host process has one feed. Several hosts do not share it.
