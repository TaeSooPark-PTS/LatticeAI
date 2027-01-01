use lattice_auth::cookies::cookie_value;
use lattice_auth::install_token::InstallToken;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use super::*;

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
    let refused = |status, detail: &str| GatewayError::Refused {
        status,
        detail: detail.to_owned(),
    };
    let expected = [
        GatewayError::NeedsSecurityKey {
            path: path.to_owned(),
        },
        refused(428, "send a version"),
        GatewayError::NotPaired,
        GatewayError::SignInRequired,
        refused(502, ""),
        GatewayError::Malformed,
        refused(303, ""),
    ];
    assert_eq!(got, expected);
    served.await.unwrap();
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
