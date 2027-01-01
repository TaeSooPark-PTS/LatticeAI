use lattice_auth::cookies::cookie_value;
use lattice_auth::install_token::InstallToken;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use super::*;
use crate::chat::{Reply, Talk};
use crate::follow::{Follow, Step};

/// Answers one connection for each reply, and returns what the client sent.
async fn host(replies: Vec<String>) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let served = tokio::spawn(async move {
        let mut asked = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            while !seen.windows(4).any(|window| window == b"\r\n\r\n") {
                let mut part = [0; 1024];
                let read = stream.read(&mut part).await.unwrap();
                assert!(read > 0, "the request ended early");
                seen.extend_from_slice(&part[..read]);
            }
            asked.push(String::from_utf8_lossy(&seen).into_owned());
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
        asked
    });
    (origin, served)
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn sent(request: &str) -> HeaderMap {
    request
        .lines()
        .skip(1)
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| {
            (
                name.parse::<HeaderName>().unwrap(),
                value.parse::<HeaderValue>().unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn the_installation_and_the_person_are_named_apart() {
    let dir = tempfile::tempdir().unwrap();
    let token = InstallToken::load_or_create(dir.path()).unwrap();
    let signed_in = reply(
        "200 OK",
        "set-cookie: session_token=person-1; HttpOnly; Max-Age=86400; Path=/\r\n",
        "{}",
    );
    let signed_out = reply(
        "200 OK",
        "set-cookie: session_token=\"\"; HttpOnly; Max-Age=0; Path=/\r\n",
        "{}",
    );
    let replies = vec![signed_in, signed_out, reply("200 OK", "", "{}")];
    let (origin, served) = host(replies).await;
    let gateway = Gateway::new(Host::new(&origin, Some(token.expose())).unwrap()).unwrap();

    let body = json!({"a": 1});
    gateway
        .send(Method::POST, "/login", Some(&body))
        .await
        .unwrap();
    assert!(gateway.signed_in());
    assert!(!format!("{gateway:?}").contains("person-1"));
    gateway
        .send(Method::POST, "/logout", Some(&body))
        .await
        .unwrap();
    assert!(!gateway.signed_in());
    gateway.send(Method::GET, "/health", None).await.unwrap();

    let asked: Vec<HeaderMap> = served
        .await
        .unwrap()
        .iter()
        .map(|request| sent(request))
        .collect();
    let person = |headers: &HeaderMap| {
        let cookie = headers.get(COOKIE).and_then(|value| value.to_str().ok());
        cookie_value(cookie, SESSION_COOKIE_NAME)
    };
    for headers in &asked {
        assert!(token.presented_by(headers));
        assert!(!headers.contains_key("authorization"));
        assert_eq!(headers[ORIGIN], origin.as_str());
        assert_eq!(headers[CLIENT_HEADER], CLIENT_NAME);
    }
    let people: Vec<_> = asked.iter().map(person).collect();
    assert_eq!(people, [None, Some("person-1".to_owned()), None]);
}

#[tokio::test]
async fn refusals_tell_what_the_person_can_do() {
    let signature = r#"{"error":"signature_required","detail":"needs a key"}"#;
    let other = r#"{"error":"version_required","detail":"send a version"}"#;
    let replies = vec![
        reply("428 Precondition Required", "", signature),
        reply("428 Precondition Required", "", other),
        reply(
            "401 Unauthorized",
            "",
            r#"{"error":"local_token_required"}"#,
        ),
        reply("401 Unauthorized", "", r#"{"detail":"sign in"}"#),
        reply("502 Bad Gateway", "", "<html>"),
        reply("200 OK", "", "<html>"),
        reply("303 See Other", "location: http://127.0.0.1:1/\r\n", ""),
    ];
    let (origin, served) = host(replies).await;
    let gateway = Gateway::new(Host::new(&origin, None).unwrap()).unwrap();
    let path = "/api/proposals/7/approve";
    let mut got = Vec::new();
    for _ in 0..7 {
        got.push(
            gateway
                .send(Method::POST, path, None)
                .await
                .expect_err("refused"),
        );
    }
    let refused = |status, body: Value| {
        let status = StatusCode::from_u16(status).unwrap();
        GatewayError::Refused(Box::new(Refusal::read(status, body)))
    };
    let expected = [
        GatewayError::NeedsSecurityKey {
            path: path.to_owned(),
        },
        refused(
            428,
            json!({"error": "version_required", "detail": "send a version"}),
        ),
        GatewayError::NotPaired,
        GatewayError::SignInRequired,
        refused(502, Value::Null),
        GatewayError::Malformed,
        refused(303, Value::Null),
    ];
    assert_eq!(got, expected);
    served.await.unwrap();
}

#[test]
fn the_same_status_keeps_its_different_reasons() {
    let read = |body| Refusal::read(StatusCode::CONFLICT, body);
    let unknown = read(json!({"code": "unknown_size", "detail": "말", "need_bytes": 7}));
    assert_eq!(unknown.code.as_deref(), Some("unknown_size"));
    assert_eq!(unknown.body["need_bytes"], 7);
    let conflict = read(json!({"detail": {"code": "conflict", "detail": "말"}}));
    assert_eq!(conflict.code.as_deref(), Some("conflict"));
    let press = read(json!({"detail": {"error": "needs_press", "message": "말"}}));
    assert_eq!(press.code.as_deref(), Some("needs_press"));
    for refusal in [unknown, conflict, press] {
        assert_eq!(refusal.detail, "말");
    }
}

#[tokio::test]
async fn an_answer_arrives_while_the_host_still_writes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (heard, mut waits) = tokio::sync::mpsc::channel::<()>(1);
    let served = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut part = [0; 4096];
        let read = stream.read(&mut part).await.unwrap();
        let asked = String::from_utf8_lossy(&part[..read]).into_owned();
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream; charset=utf-8\r\n\
            connection: close\r\n\r\n: keepalive\n\ndata: {\"chunk\":\"안녕\"}\n\n";
        stream.write_all(head.as_bytes()).await.unwrap();
        waits.recv().await.unwrap();
        let rest = b"data: {\"chunk\":\"!\"}\n\ndata: [DONE]\n\n";
        stream.write_all(rest).await.unwrap();
        asked
    });
    let gateway = Gateway::new(Host::new(&origin, Some("tok-1")).unwrap()).unwrap();
    gateway.speak(Language::Korean);
    let mut talk = Talk::default();
    let question = talk.begin("안녕", false);
    let mut reply = Reply::ask(&gateway, &question).await.unwrap();
    while let Some(pieces) = reply.next().await.unwrap() {
        talk.hear(pieces);
        let _ = heard.send(()).await;
    }
    assert_eq!(talk.last_answer(), Some("안녕!"));
    let asked = served.await.unwrap();
    let headers = sent(&asked);
    assert_eq!(headers[LOCAL_TOKEN_HEADER], "tok-1");
    assert_eq!(headers[LANGUAGE_HEADER], "ko");
    assert_eq!(headers[ACCEPT], EVENTS);
}

#[tokio::test]
async fn a_stream_that_breaks_off_or_never_was_one_is_not_an_answer() {
    let events = "content-type: text/event-stream\r\n";
    let signature = r#"{"error":"signature_required"}"#;
    let replies = vec![
        reply("200 OK", events, "data: {\"chunk\":\"half\"}\n\n"),
        reply("200 OK", "content-type: application/json\r\n", "{}"),
        reply("428 Precondition Required", "", signature),
        reply(
            "400 Bad Request",
            "",
            r#"{"error":"no_model_loaded","detail":"no model"}"#,
        ),
    ];
    let (origin, served) = host(replies).await;
    let gateway = Gateway::new(Host::new(&origin, None).unwrap()).unwrap();
    let mut got = Vec::new();
    for _ in 0..4 {
        got.push(match Reply::ask(&gateway, &json!({})).await {
            Ok(mut reply) => {
                assert!(reply.next().await.unwrap().is_some());
                reply.next().await.unwrap_err()
            }
            Err(error) => error,
        });
    }
    served.await.unwrap();
    assert_eq!(got[0], GatewayError::Interrupted);
    assert_eq!(got[1], GatewayError::Malformed);
    assert!(matches!(&got[2], GatewayError::NeedsSecurityKey { path } if path == "/chat"));
    let GatewayError::Refused(refusal) = &got[3] else {
        panic!("{got:?}");
    };
    assert_eq!(refusal.code.as_deref(), Some("no_model_loaded"));
}

#[tokio::test]
async fn a_path_cannot_lead_to_another_host() {
    let gateway = Gateway::new(Host::new("http://127.0.0.1:9", Some("t")).unwrap()).unwrap();
    for path in [
        "//evil.example/a",
        "http://evil.example",
        "@evil.example",
        "health",
        "/\\evil.example/a",
    ] {
        let error = gateway.send(Method::GET, path, None).await.unwrap_err();
        assert_eq!(error, GatewayError::Malformed, "{path}");
    }
}

/// The boundary check of `xtask` reads only `rust/`, so this workspace keeps the rule itself.
/// `tokio-tungstenite` is here without its `connect` feature: it frames what egress opened.
#[test]
fn no_crate_of_the_desktop_has_its_own_http_client() {
    let manifests = [
        include_str!("../../Cargo.toml"),
        include_str!("../../../Cargo.toml"),
        include_str!("../../../lattice-desktop/Cargo.toml"),
    ];
    for client in ["reqwest", "hyper", "ureq", "curl", "tungstenite"] {
        for manifest in manifests {
            let named = manifest.lines().any(|line| line.starts_with(client));
            assert!(!named, "{client} belongs to lattice-egress");
        }
    }
}

#[tokio::test]
async fn a_closed_port_is_not_a_broken_answer() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let gateway = Gateway::new(Host::new(&origin, None).unwrap()).unwrap();
    let error = gateway
        .send(Method::GET, "/health", None)
        .await
        .unwrap_err();
    assert_eq!(error, GatewayError::Unreachable);
}

fn event(seq: u64, name: &str) -> String {
    format!("id: {seq}\nevent: {name}\ndata: {{\"event\":\"{name}\",\"seq\":{seq}}}\n\n")
}

#[tokio::test]
async fn a_run_is_followed_across_broken_connections_and_lost_events() {
    let stream = |body: &str| reply("200 OK", "content-type: text/event-stream\r\n", body);
    let changed = |seq| event(seq, "task_changed");
    let first = format!(": keepalive\n\n{}{}", changed(1), changed(2));
    let gap = format!("{}{}{}", changed(2), changed(3), changed(7));
    let state = json!({"seq": 8, "finished": false});
    let end = format!("{}{}", changed(9), event(10, "run_finished"));
    let replies = vec![
        stream(&first),
        stream(&gap),
        reply("200 OK", "", &state.to_string()),
        stream(&end),
    ];
    let (origin, served) = host(replies).await;
    let gateway = Gateway::new(Host::new(&origin, None).unwrap()).unwrap();
    let mut follow = Follow::new(&gateway, "/runs/r", 0);
    let mut seen = Vec::new();
    while let Some(step) = follow.next().await.unwrap() {
        seen.push(match step {
            Step::Event(event) => event["seq"].as_u64().unwrap(),
            Step::Snapshot(shown) => {
                assert_eq!(shown, state);
                800
            }
        });
    }
    assert_eq!(seen, [1, 2, 3, 800, 9, 10]);
    assert_eq!(
        follow.next().await,
        Ok(None),
        "a finished run is not asked again"
    );
    let asked = served.await.unwrap();
    let paths: Vec<&str> = asked
        .iter()
        .map(|request| request.split(' ').nth(1).unwrap())
        .collect();
    let events = |after| format!("/runs/r/events?after={after}");
    assert_eq!(paths, [&events(0), &events(2), "/runs/r", &events(8)]);
}
