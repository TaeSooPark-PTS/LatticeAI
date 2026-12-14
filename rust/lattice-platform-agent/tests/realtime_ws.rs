use std::collections::HashMap;
use std::sync::Arc;

use lattice_auth::{AuthConfig, AuthState};
use lattice_platform_core::workspaceos::realtime::{router, RealtimeState};
use lattice_pycompat::pyjson::OrderedMap;
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::{connect, Message};

#[tokio::test]
async fn realtime_websocket_replays_after_last_event_id_and_streams_live() {
    let auth = AuthState::new(AuthConfig::from_map(&HashMap::new(), None));
    let state = RealtimeState::new(auth);
    let bus = Arc::clone(&state.bus);

    let mut ev1 = OrderedMap::new();
    ev1.insert("area", json!("brain"));
    ev1.insert("event_type", json!("before_cursor"));
    ev1.insert("workspace_id", json!("personal"));
    let first = bus.publish(ev1);
    let first_seq = first.get("seq").and_then(Value::as_u64).unwrap();

    let mut ev2 = OrderedMap::new();
    ev2.insert("area", json!("brain"));
    ev2.insert("event_type", json!("replayed_event"));
    ev2.insert("workspace_id", json!("personal"));
    bus.publish(ev2);

    let mut ev_other = OrderedMap::new();
    ev_other.insert("area", json!("brain"));
    ev_other.insert("event_type", json!("secret_team_event"));
    ev_other.insert("workspace_id", json!("team-hidden"));
    bus.publish(ev_other);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router(state)).await;
    });

    let ws_url =
        format!("ws://{addr}/api/realtime/ws?workspace_id=personal&last_event_id=rt:{first_seq}");
    let bus_pub = Arc::clone(&bus);
    let messages = tokio::task::spawn_blocking(move || {
        let (mut socket, _) = connect(&ws_url).expect("ws connect");
        let first_msg = socket.read().expect("read replayed");
        let mut out = vec![first_msg.into_text().unwrap().to_string()];

        let mut live = OrderedMap::new();
        live.insert("area", json!("workflow"));
        live.insert("event_type", json!("live_ws_event"));
        live.insert("workspace_id", json!("personal"));
        bus_pub.publish(live);

        let second_msg = socket.read().expect("read live");
        out.push(second_msg.into_text().unwrap().to_string());

        socket.send(Message::Text("ping".into())).unwrap();
        let pong_msg = socket.read().expect("read pong");
        out.push(pong_msg.into_text().unwrap().to_string());
        let _ = socket.close(None);
        out
    })
    .await
    .unwrap();

    handle.abort();

    assert!(messages[0].contains("replayed_event"), "{}", messages[0]);
    assert!(messages[1].contains("live_ws_event"), "{}", messages[1]);
    assert!(messages[2].contains("\"pong\""), "{}", messages[2]);
    for m in &messages {
        assert!(!m.contains("secret_team_event"), "scope leak: {m}");
        assert!(
            !m.contains("before_cursor"),
            "duplicate replay before cursor: {m}"
        );
    }
}
