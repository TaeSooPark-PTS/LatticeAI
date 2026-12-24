//! Drives the outbound proxy over real sockets, on both of its routes.
//!
//! The servers listen on this machine and are asked at the unspecified
//! address, which counts as another machine and still ends here.
#![cfg(unix)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::response::Redirect;
use axum::routing::{any, get};
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use lattice_egress::credentials::{Credential, Vault};
use lattice_egress::egressd::{EgressdProgram, Ended, ProgramPin};
use lattice_egress::fault::FaultKind;
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::permit::{EgressScope, PermitDesk, PermitRefusal, PolicyChange};
use lattice_egress::policy::Refusal;
use lattice_egress::proxy::{
    Carried, ChainJournal, EgressAction, EgressEvent, EgressJournal, JournalError, OutboundProxy,
    SocketMessage,
};
use lattice_egress::{Body, Client, Error, Url};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

const KEPT: &str = "kept-value-0001";
const NOTHING: Carried = Carried {
    private_data: false,
    tainted_input: false,
};
const JOINED: Carried = Carried {
    private_data: true,
    tainted_input: true,
};

fn pattern() -> String {
    format!("sk-{}", "a1B2c3D4e5F6g7H8i9J0k1L2")
}

/// A journal that can be told to fail.
#[derive(Debug, Default)]
struct Journal {
    chain: ChainJournal,
    broken: AtomicBool,
}

impl EgressJournal for Journal {
    fn record(&self, event: &EgressEvent) -> Result<(), JournalError> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(JournalError("the disk is full".to_owned()));
        }
        self.chain.record(event)
    }
}

struct Rig {
    proxy: Arc<OutboundProxy>,
    journal: Arc<Journal>,
    daemon: bool,
}

impl Rig {
    fn new(daemon: bool) -> Self {
        let desk = Arc::new(PermitDesk::new(1).expect("desk"));
        let vault = Arc::new(Vault::default());
        let journal = Arc::new(Journal::default());
        let kept: Arc<dyn EgressJournal> = Arc::<Journal>::clone(&journal);
        let proxy = if daemon {
            let path = Path::new(env!("CARGO_BIN_EXE_lattice-egressd"));
            let program = EgressdProgram {
                path: path.to_owned(),
                pin: ProgramPin::of_file(path).expect("digest"),
            };
            OutboundProxy::through_daemon(program, desk, vault, kept)
        } else {
            OutboundProxy::direct(desk, vault, kept)
        };
        Self {
            proxy: Arc::new(proxy),
            journal,
            daemon,
        }
    }

    fn both() -> [Self; 2] {
        [Self::new(false), Self::new(true)]
    }

    fn client(&self, purpose: HttpPurpose, origin: &str) -> Client {
        HttpClientSpec::new(purpose)
            .bypass_proxy()
            .build()
            .expect("client")
            .for_origin(origin)
            .through(Arc::clone(&self.proxy))
    }

    fn events(&self, action: EgressAction) -> Vec<EgressEvent> {
        let links = self.journal.chain.links();
        assert!(ChainJournal::follows(&links));
        let events = links.into_iter().map(|link| link.event);
        events.filter(|event| event.action == action).collect()
    }
}

#[derive(Clone, Default)]
struct Seen {
    hits: Arc<AtomicUsize>,
    bodies: Arc<Mutex<Vec<String>>>,
    heads: Arc<Mutex<Vec<HeaderMap>>>,
}

impl Seen {
    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }

    fn text(&self) -> String {
        let heads = format!("{:?}", self.heads.lock().expect("heads"));
        heads + &self.bodies.lock().expect("bodies").join("\n")
    }
}

async fn listen(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    tokio::spawn(async move { axum::serve(listener, router).await.expect("serve") });
    format!("http://0.0.0.0:{port}")
}

async fn echo(State(seen): State<Seen>, headers: HeaderMap, body: String) -> String {
    seen.hits.fetch_add(1, Ordering::SeqCst);
    seen.heads.lock().expect("heads").push(headers);
    seen.bodies.lock().expect("bodies").push(body.clone());
    body
}

async fn echoing() -> (String, Seen) {
    let seen = Seen::default();
    let router = Router::new().fallback(any(echo)).with_state(seen.clone());
    (listen(router).await, seen)
}

/// Sends one part of a body and holds the rest back.
async fn dripping() -> String {
    let drip = || async {
        let first = futures_util::stream::iter([Ok::<_, std::io::Error>("first")]);
        axum::body::Body::from_stream(first.chain(futures_util::stream::pending()))
    };
    listen(Router::new().fallback(any(drip))).await
}

fn refusal(error: &Error) -> Option<Refusal> {
    error.denied().map(|denied| denied.refusal)
}

fn fault(error: &Error) -> Option<FaultKind> {
    match error {
        Error::Fault(fault) => Some(fault.kind()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_is_recorded_before_it_leaves() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let sent = client
            .post(format!("{origin}/v1?private-words"))
            .body("{\"a\":1}");
        let response = sent.send().await.expect("response");
        assert_eq!(response.text().await.expect("text"), "{\"a\":1}");
        let events = rig.events(EgressAction::Send);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].origin, origin);
        assert_eq!(events[0].policy_epoch, 1);
        assert!(events[0].permit.is_some() && events[0].bytes > 7);
        assert!(!format!("{events:?}").contains("private-words"));
    }
    assert_eq!(seen.hits(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_secret_reaches_the_server() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        let credential = Credential::bearer("other", "https://a.example", KEPT);
        rig.proxy.vault().put(credential.expect("credential"));
        let content = format!(r#"{{"text":"{} and {KEPT}"}}"#, pattern());
        let model = rig.client(HttpPurpose::ModelProvider, &origin);
        let cleaned = model.post(&origin).body(content.clone()).send().await;
        assert!(cleaned.expect("cleaned").status().is_success());
        assert_eq!(rig.events(EgressAction::Send)[0].redactions, 1);

        let server = rig.client(HttpPurpose::McpServer, &origin);
        let web = rig.client(HttpPurpose::WebFetch, &origin);
        let large = format!("{content}{}", " ".repeat(200_000));
        let refused = [
            server.post(&origin).body(content),
            server.post(&origin).body(large),
            server.post(&origin).header("x-note", KEPT),
            web.get(format!("{origin}/?q={}", pattern())),
            web.get(&origin)
                .header("authorization", "Bearer opaque-value"),
        ];
        for request in refused {
            let error = request.send().await.expect_err("secret");
            assert_eq!(refusal(&error), Some(Refusal::Secret));
            assert!(!error.to_string().contains(KEPT));
        }
        assert_eq!(rig.events(EgressAction::Refused).len(), 5);
    }
    assert_eq!(seen.hits(), 2);
    let seen = seen.text();
    assert!(seen.contains("and") && !seen.contains(KEPT) && !seen.contains(&pattern()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_named_credential_is_added_for_its_own_origin() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        let own = Credential::bearer("own", &origin, KEPT).expect("credential");
        let other = Credential::bearer("other", "https://a.example", KEPT).expect("credential");
        rig.proxy.vault().put(own);
        rig.proxy.vault().put(other);
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let response = client.get(&origin).credential("own").send().await;
        assert!(response.expect("response").status().is_success());
        let error = client.get(&origin).credential("other").send().await;
        let error = error.expect_err("another origin");
        assert_eq!(fault(&error), Some(FaultKind::Credential));
        assert!(!format!("{:?}", rig.journal.chain.links()).contains(KEPT));
    }
    assert_eq!(seen.hits(), 2);
    assert_eq!(seen.text().matches(KEPT).count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn private_data_and_untrusted_input_do_not_leave_together() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let joined = client
            .post(&origin)
            .body("{}")
            .carrying(JOINED)
            .send()
            .await;
        assert_eq!(
            refusal(&joined.expect_err("joined")),
            Some(Refusal::TaintedPrivate)
        );
        for carried in [
            Carried {
                private_data: true,
                ..NOTHING
            },
            Carried {
                tainted_input: true,
                ..NOTHING
            },
        ] {
            let alone = client.post(&origin).body("{}").carrying(carried).send();
            assert!(alone.await.is_ok());
        }
    }
    assert_eq!(seen.hits(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_when_the_record_cannot_be_kept() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        rig.journal.broken.store(true, Ordering::SeqCst);
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let error = client.post(&origin).body("{}").send().await;
        assert_eq!(
            refusal(&error.expect_err("unrecorded")),
            Some(Refusal::Unrecorded)
        );
    }
    assert_eq!(seen.hits(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permit_of_the_caller_is_judged() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let scope = |url: &str| {
            let url = Url::parse(url).expect("address");
            EgressScope::of(HttpPurpose::ModelProvider, &url).expect("scope")
        };
        let desk = rig.proxy.desk();
        let long = Duration::from_secs(30);
        let short = Duration::from_millis(1);
        let expired = desk.issue(scope(&origin), 1000, short).expect("permit");
        let small = desk.issue(scope(&origin), 5, long).expect("permit");
        let elsewhere = desk.issue(scope("https://a.example"), 1000, long);
        let old = desk.issue(scope(&origin), 1000, long).expect("permit");
        tokio::time::sleep(Duration::from_millis(5)).await;
        for (permit, reason) in [
            (expired, PermitRefusal::Expired),
            (small, PermitRefusal::OverBytes),
            (elsewhere.expect("permit"), PermitRefusal::Scope),
        ] {
            let sent = client.post(&origin).body("{}").permit(permit).send().await;
            let error = sent.expect_err("refused");
            assert_eq!(fault(&error), Some(FaultKind::Permit(reason)));
        }
        assert!(rig.proxy.apply(PolicyChange::Epoch(2)).await.is_some());
        let sent = client.post(&origin).body("{}").permit(old).send().await;
        assert_eq!(
            fault(&sent.expect_err("old epoch")),
            Some(FaultKind::Permit(PermitRefusal::OldPolicyEpoch))
        );
        let fresh = desk_issue(&rig, scope(&origin));
        let sent = client.post(&origin).body("{}").permit(fresh).send().await;
        assert!(sent.is_ok());
    }
    assert_eq!(seen.hits(), 2);
}

fn desk_issue(rig: &Rig, scope: EgressScope) -> lattice_egress::permit::EgressPermit {
    let life = Duration::from_secs(30);
    rig.proxy.desk().issue(scope, 1000, life).expect("permit")
}

#[tokio::test(flavor = "multi_thread")]
async fn going_local_closes_every_open_response() {
    let origin = dripping().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let mut open = client.post(&origin).body("{}").send().await.expect("open");
        assert_eq!(
            open.chunk().await.expect("part").as_deref(),
            Some(&b"first"[..])
        );
        let waiting = tokio::spawn(async move { open.chunk().await });
        tokio::time::sleep(Duration::from_millis(50)).await;

        let withdrawal = rig.proxy.apply(PolicyChange::LocalOnly(true)).await;
        let withdrawal = withdrawal.expect("withdrawn");
        assert_eq!(withdrawal.disclosed.len(), 1);
        assert_eq!(withdrawal.disclosed[0].origin, origin);
        assert!(withdrawal.disclosed[0].bytes > 2 && withdrawal.recorded);
        let ended = withdrawal.daemon.map(|revocation| revocation.ended);
        assert_eq!(ended.is_some(), rig.daemon);
        assert_ne!(ended, Some(Ended::Idle));
        let cut = tokio::time::timeout(Duration::from_secs(5), waiting).await;
        assert!(cut.expect("ends").expect("task").is_err());

        let refused = client.post(&origin).body("{}").send().await;
        assert_eq!(
            refusal(&refused.expect_err("local only")),
            Some(Refusal::LocalOnly)
        );
        assert_eq!(rig.events(EgressAction::Revocation).len(), 1);
        rig.proxy.apply(PolicyChange::LocalOnly(false)).await;
        assert!(client.post(&origin).body("{}").send().await.is_ok());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_that_waits_for_its_answer_ends_with_the_permission() {
    let silent = || async { std::future::pending::<&'static str>().await };
    let origin = listen(Router::new().fallback(any(silent))).await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let request = client.post(&origin).body("{}");
        let waiting = tokio::spawn(async move { request.send().await });
        while rig.events(EgressAction::Send).is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        rig.proxy.apply(PolicyChange::Withdrawn).await;
        let ended = tokio::time::timeout(Duration::from_secs(5), waiting).await;
        let error = ended.expect("ends").expect("task").expect_err("cut");
        assert_eq!(fault(&error), Some(FaultKind::Revoked));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_hop_of_a_redirect_is_judged_and_recorded() {
    let (landing, seen) = echoing().await;
    let away = format!("{landing}/there?token=signed-by-the-server");
    let leak = format!("{landing}/?q={KEPT}");
    let inward = landing.replace("0.0.0.0", "127.0.0.1");
    let router = Router::new()
        .route(
            "/away",
            get(move || async move { Redirect::temporary(&away) }),
        )
        .route(
            "/leak",
            get(move || async move { Redirect::temporary(&leak) }),
        )
        .route(
            "/inward",
            get(move || async move { Redirect::temporary(&inward) }),
        )
        .route(
            "/loop",
            get(|uri: Uri| async move { Redirect::temporary(uri.path()) }),
        );
    let origin = listen(router).await;
    for rig in Rig::both() {
        let credential = Credential::bearer("hub", &origin, KEPT).expect("credential");
        rig.proxy.vault().put(credential);
        let client = rig.client(HttpPurpose::WebFetch, &origin);
        let followed = client
            .get(format!("{origin}/away"))
            .credential("hub")
            .send();
        let followed = followed.await.expect("followed");
        assert_eq!(followed.url().path(), "/there");
        let origins: Vec<String> = rig
            .events(EgressAction::Send)
            .into_iter()
            .map(|event| event.origin)
            .collect();
        assert_eq!(origins, [origin.clone(), landing.clone()]);

        let leaked = client.get(format!("{origin}/leak")).send().await;
        assert_eq!(refusal(&leaked.expect_err("leak")), Some(Refusal::Secret));
        for path in ["inward", "loop"] {
            let error = client.get(format!("{origin}/{path}")).send().await;
            assert_eq!(
                fault(&error.expect_err(path)),
                Some(FaultKind::Redirect),
                "{path}"
            );
        }
    }
    assert_eq!(seen.hits(), 2);
    assert!(!seen.text().contains("authorization"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_or_streamed_upload_to_the_own_network_arrives_whole() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::LocalService, &origin);
        let parts = std::iter::repeat_with(|| Ok::<_, std::io::Error>("0123456789")).take(1000);
        let body = Body::wrap_stream(futures_util::stream::iter(parts.collect::<Vec<_>>()));
        let answer = client
            .post(&origin)
            .body(body)
            .send()
            .await
            .expect("answer");
        assert_eq!(answer.text().await.expect("text").len(), 10_000);
    }
    assert_eq!(seen.hits(), 2);
}

/// Accepts WebSockets, echoes messages, and pings before each echo.
async fn socket_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let kept = Arc::clone(&seen);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let kept = Arc::clone(&kept);
            tokio::spawn(async move {
                let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                while let Some(Ok(message)) = socket.next().await {
                    kept.lock().expect("seen").push(format!("{message:?}"));
                    if message.is_text() || message.is_binary() {
                        let ping = Message::Ping(b"there?".to_vec().into());
                        if socket.send(ping).await.is_err() || socket.send(message).await.is_err() {
                            return;
                        }
                    }
                }
            });
        }
    });
    (format!("http://0.0.0.0:{port}"), seen)
}

fn text(content: &str) -> SocketMessage {
    SocketMessage::Text(content.to_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn each_message_of_a_socket_is_judged_and_recorded() {
    let (origin, seen) = socket_server().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let mut socket = client.get(&origin).open_socket().await.expect("socket");
        let secret = format!(r#"{{"text":"{}"}}"#, pattern());
        for (sent, back) in [
            ("{\"a\":1}", "{\"a\":1}"),
            (secret.as_str(), "{\"text\":\"[REDACTED_SECRET]\"}"),
        ] {
            socket.send(text(sent), NOTHING).await.expect("send");
            let answer = socket.next().await.expect("open").expect("message");
            assert_eq!(answer, text(back));
        }
        let raw = SocketMessage::Binary(pattern().into_bytes());
        let refused = socket.send(raw, NOTHING).await.expect_err("secret");
        assert_eq!(refusal(&refused), Some(Refusal::Secret));
        let refused = socket.send(text("{}"), JOINED).await.expect_err("joined");
        assert_eq!(refusal(&refused), Some(Refusal::TaintedPrivate));
        let binary = SocketMessage::Binary(vec![7; 100_000]);
        socket.send(binary.clone(), NOTHING).await.expect("send");
        assert_eq!(socket.next().await.expect("open").expect("message"), binary);
        assert_eq!(rig.events(EgressAction::Send).len(), 4);
        assert_eq!(rig.events(EgressAction::Refused).len(), 2);
        socket.close().await.expect("close");
    }
    let seen = seen.lock().expect("seen").join("\n");
    assert!(seen.contains("Pong") && !seen.contains(&pattern()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_socket_ends_with_the_permission() {
    let (origin, _) = socket_server().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let mut socket = client.get(&origin).open_socket().await.expect("socket");
        socket.send(text("{}"), NOTHING).await.expect("send");
        socket.next().await.expect("open").expect("message");
        let waiting = tokio::spawn(async move { (socket.next().await, socket) });
        tokio::time::sleep(Duration::from_millis(50)).await;
        let withdrawal = rig.proxy.apply(PolicyChange::Epoch(2)).await;
        assert_eq!(withdrawal.expect("withdrawn").disclosed.len(), 1);
        let ended = tokio::time::timeout(Duration::from_secs(5), waiting).await;
        let (last, mut socket) = ended.expect("ends").expect("task");
        let error = last.expect("told").expect_err("cut");
        assert_eq!(fault(&error), Some(FaultKind::Revoked));
        assert!(socket.send(text("{}"), NOTHING).await.is_err());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_socket_needs_a_server_that_speaks_it_and_a_purpose_that_sends() {
    let (origin, seen) = echoing().await;
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let error = client.get(&origin).open_socket().await.expect_err("plain");
        assert!(error.is_request(), "{error}");
        let web = rig.client(HttpPurpose::WebFetch, &origin);
        let error = web
            .get(&origin)
            .open_socket()
            .await
            .expect_err("reads only");
        assert_eq!(refusal(&error), Some(Refusal::Method));
    }
    assert_eq!(seen.hits(), 2);
}

/// `openssl s_server` with a certificate that nobody signed.
struct SelfSigned {
    server: std::process::Child,
    port: u16,
    _files: tempfile::TempDir,
}

impl SelfSigned {
    fn start() -> Self {
        let files = tempfile::tempdir().expect("folder");
        let quiet = std::process::Stdio::null;
        let made = std::process::Command::new("openssl")
            .current_dir(files.path())
            .args([
                "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2",
            ])
            .args([
                "-subj",
                "/CN=0.0.0.0",
                "-keyout",
                "key.pem",
                "-out",
                "cert.pem",
            ])
            .stderr(quiet())
            .status()
            .expect("openssl");
        assert!(made.success());
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|free| free.local_addr())
            .expect("port")
            .port();
        let server = std::process::Command::new("openssl")
            .current_dir(files.path())
            .args([
                "s_server", "-quiet", "-www", "-key", "key.pem", "-cert", "cert.pem",
            ])
            .args(["-accept", &port.to_string()])
            .stdin(quiet())
            .stdout(quiet())
            .stderr(quiet())
            .spawn()
            .expect("server");
        let started = Self {
            server,
            port,
            _files: files,
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < deadline, "the server starts");
            std::thread::sleep(Duration::from_millis(20));
        }
        started
    }
}

impl Drop for SelfSigned {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

fn whole(error: &Error) -> String {
    let mut text = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(inner) = cause {
        text = format!("{text}: {inner}");
        cause = inner.source();
    }
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn a_certificate_that_nobody_signed_is_refused() {
    let server = SelfSigned::start();
    let origin = format!("https://0.0.0.0:{}", server.port);
    for rig in Rig::both() {
        let client = rig.client(HttpPurpose::ModelProvider, &origin);
        let error = client.post(&origin).body("{}").send().await;
        let error = error.expect_err("untrusted");
        assert!(error.is_connect(), "{}", whole(&error));
        assert!(whole(&error).contains("certificate"), "{}", whole(&error));
    }
}
