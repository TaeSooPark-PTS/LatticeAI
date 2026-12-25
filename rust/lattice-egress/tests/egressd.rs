//! Drives the real `lattice-egressd` program over real sockets.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lattice_egress::credentials::{Credential, Vault};
use lattice_egress::dial::Call;
use lattice_egress::egressd::{Egressd, EgressdProgram, Ended, ProgramPin, ACK_LIMIT};
use lattice_egress::fault::{Fault, FaultKind};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::permit::{EgressPermit, Lease, PermitDesk, PermitRefusal, PolicyChange};
use lattice_egress::{Body, Method, Response, Url};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const TTL: Duration = Duration::from_secs(30);
const PATIENCE: Duration = Duration::from_secs(10);

fn daemon_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_lattice-egressd"))
}

fn pinned(path: &Path) -> EgressdProgram {
    EgressdProgram {
        path: path.to_owned(),
        pin: ProgramPin::of_file(path).expect("digest"),
    }
}

struct Host {
    desk: Arc<PermitDesk>,
    vault: Arc<Vault>,
    daemon: Arc<Egressd>,
}

impl Host {
    fn new() -> Self {
        Self::with(pinned(&daemon_path()))
    }

    fn with(program: EgressdProgram) -> Self {
        let desk = Arc::new(PermitDesk::new(1).expect("desk"));
        let vault = Arc::new(Vault::default());
        let daemon = Egressd::new(program, Arc::clone(&desk), Arc::clone(&vault));
        Self {
            desk,
            vault,
            daemon: Arc::new(daemon),
        }
    }

    fn permit(&self, call: &Call, max_bytes: u64) -> (EgressPermit, Lease) {
        let scope = call.scope().expect("scope");
        let permit = self
            .desk
            .issue(scope.clone(), max_bytes, TTL)
            .expect("permit");
        let lease = self.desk.charge(&permit, &scope, 0).expect("lease");
        (permit, lease)
    }

    async fn send(&self, call: Call) -> Result<Response, Fault> {
        let (permit, lease) = self.permit(&call, u64::MAX);
        self.daemon.send(call, &permit, &lease).await
    }
}

fn call(method: Method, url: &str) -> Call {
    let spec = HttpClientSpec::new(HttpPurpose::ModelProvider).bypass_proxy();
    Call::new(spec, method, Url::parse(url).expect("address"))
}

/// A server that keeps every request and answers through `reply`.
struct Server {
    origin: String,
    hits: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<String>>>,
    closed: Arc<AtomicUsize>,
}

#[derive(Clone, Copy)]
enum Reply {
    Echo,
    Endless,
    Large(usize),
    Upgrade,
}

async fn serve(reply: Reply) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let server = Server {
        origin,
        hits: Arc::default(),
        seen: Arc::default(),
        closed: Arc::default(),
    };
    let (hits, seen, closed) = (
        Arc::clone(&server.hits),
        Arc::clone(&server.seen),
        Arc::clone(&server.closed),
    );
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (hits, seen, closed) = (Arc::clone(&hits), Arc::clone(&seen), Arc::clone(&closed));
            tokio::spawn(async move {
                converse(stream, reply, &hits, &seen).await;
                closed.fetch_add(1, Ordering::SeqCst);
            });
        }
    });
    server
}

async fn converse(
    mut stream: TcpStream,
    reply: Reply,
    hits: &AtomicUsize,
    seen: &Mutex<Vec<String>>,
) {
    let mut buffer = Vec::new();
    loop {
        let Some((head, body)) = request(&mut stream, &mut buffer).await else {
            return;
        };
        hits.fetch_add(1, Ordering::SeqCst);
        seen.lock().expect("seen").push(head);
        let answer = match reply {
            Reply::Echo => {
                let mut answer = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nx-two: a\r\nx-two: b\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                answer.extend_from_slice(&body);
                answer
            }
            Reply::Large(size) => {
                let mut answer =
                    format!("HTTP/1.1 200 OK\r\ncontent-length: {size}\r\n\r\n").into_bytes();
                answer.resize(answer.len() + size, b'x');
                answer
            }
            Reply::Endless => {
                b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n5\r\nfirst\r\n".to_vec()
            }
            Reply::Upgrade => {
                b"HTTP/1.1 101 Switching Protocols\r\nconnection: upgrade\r\nupgrade: test\r\n\r\n"
                    .to_vec()
            }
        };
        if stream.write_all(&answer).await.is_err() {
            return;
        }
        match reply {
            Reply::Endless => {
                let mut rest = [0u8; 16];
                let _ = stream.read(&mut rest).await;
                return;
            }
            Reply::Upgrade => {
                let mut chunk = [0u8; 1024];
                while let Ok(read) = stream.read(&mut chunk).await {
                    if read == 0 || stream.write_all(&chunk[..read]).await.is_err() {
                        return;
                    }
                }
                return;
            }
            Reply::Echo | Reply::Large(_) => {}
        }
    }
}

async fn request(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Option<(String, Vec<u8>)> {
    let end = loop {
        if let Some(at) = buffer.windows(4).position(|four| four == b"\r\n\r\n") {
            break at + 4;
        }
        if stream.read_buf(buffer).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..end]).to_ascii_lowercase();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |value| value.trim().parse::<usize>().expect("length"));
    if head.contains("transfer-encoding: chunked") {
        while !buffer.ends_with(b"0\r\n\r\n") {
            if stream.read_buf(buffer).await.ok()? == 0 {
                return None;
            }
        }
        return Some((head, buffer.drain(..).skip(end).collect()));
    }
    while buffer.len() < end + length {
        if stream.read_buf(buffer).await.ok()? == 0 {
            return None;
        }
    }
    let body = buffer.drain(..end + length).skip(end).collect();
    Some((head, body))
}

async fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !holds() {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

fn runs(pid: u32) -> bool {
    if cfg!(windows) {
        let wanted = format!("PID eq {pid}");
        let listed = std::process::Command::new("tasklist")
            .args(["/NH", "/FO", "CSV", "/FI", &wanted])
            .output()
            .expect("tasklist");
        return String::from_utf8_lossy(&listed.stdout).contains(&format!("\"{pid}\""));
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .expect("kill")
        .success()
}

/// Stops a process where it stands, so that it answers nobody and does not end either.
fn freeze(pid: u32) {
    let mut command = if cfg!(windows) {
        let script = format!(
            "$ErrorActionPreference = 'Stop'; \
             $nt = Add-Type -Name Nt -Namespace Freeze -PassThru -MemberDefinition \
             '[DllImport(\"ntdll.dll\")] public static extern int NtSuspendProcess(IntPtr process);'; \
             exit $nt::NtSuspendProcess((Get-Process -Id {pid}).Handle)"
        );
        let mut shell = std::process::Command::new("powershell");
        shell.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
        shell
    } else {
        let mut kill = std::process::Command::new("kill");
        kill.args(["-STOP", &pid.to_string()]);
        kill
    };
    assert!(command.status().expect("freeze").success());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_and_its_response_pass_through_unchanged() {
    let server = serve(Reply::Echo).await;
    let host = Host::new();
    let body: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
    let sent = call(Method::POST, &format!("{}/v1?q=1", server.origin))
        .header(
            "x-note".parse().expect("name"),
            "caf\u{e9}".parse().expect("value"),
        )
        .body(body.clone());
    let response = host.send(sent).await.expect("response");
    assert_eq!(response.status(), 200);
    assert_eq!(response.content_length(), Some(3_000_000));
    assert_eq!(response.url().as_str(), format!("{}/v1?q=1", server.origin));
    assert_eq!(response.headers().get_all("x-two").iter().count(), 2);
    assert_eq!(response.bytes().await.expect("body"), body);
    let head = server.seen.lock().expect("seen")[0].clone();
    assert!(head.starts_with("post /v1?q=1 http/1.1"));
    assert!(head.contains("content-length: 3000000"));
    let first = host.daemon.pid().await.expect("pid");
    let again = host
        .send(call(Method::GET, &server.origin))
        .await
        .expect("response");
    assert_eq!(again.bytes().await.expect("body").len(), 0);
    assert_eq!(host.daemon.pid().await, Some(first));
    assert_eq!(server.closed.load(Ordering::SeqCst), 0, "one connection");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_body_of_unknown_length_is_streamed_and_paid_for_as_it_goes() {
    let server = serve(Reply::Echo).await;
    let host = Host::new();
    let stream = |chunks: usize| {
        let parts = (0..chunks).map(|_| Ok::<_, std::io::Error>(vec![b'y'; 70_000]));
        Body::wrap_stream(futures_util::stream::iter(parts))
    };
    let sent = call(Method::POST, &server.origin).body(stream(30));
    assert_eq!(sent.body_bytes(), None);
    let response = host.send(sent).await.expect("response");
    assert!(response.bytes().await.expect("body").len() > 2_100_000);
    let sent = call(Method::POST, &server.origin).body(stream(30));
    let (permit, lease) = host.permit(&sent, 1_000_000);
    let refused = host.daemon.send(sent, &permit, &lease).await;
    assert_eq!(
        refused.expect_err("bytes").kind(),
        FaultKind::Permit(PermitRefusal::OverBytes)
    );
    assert_eq!(server.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_refuses_what_the_permit_does_not_cover() {
    let server = serve(Reply::Echo).await;
    let host = Host::new();
    let plain = || call(Method::POST, &server.origin).body("0123456789");
    let refusal = |sent: Result<Response, Fault>| sent.expect_err("refusal").kind();

    let (small, lease) = host.permit(&plain(), 20);
    let sent = host.daemon.send(plain(), &small, &lease).await;
    assert_eq!(refusal(sent), FaultKind::Permit(PermitRefusal::OverBytes));

    let (elsewhere, lease) = host.permit(&call(Method::POST, "https://api.example.com/"), 999);
    let sent = host.daemon.send(plain(), &elsewhere, &lease).await;
    assert_eq!(refusal(sent), FaultKind::Permit(PermitRefusal::Scope));

    let scope = plain().scope().expect("scope");
    let life = Duration::from_millis(30);
    let brief = host.desk.issue(scope.clone(), 999, life).expect("permit");
    let lease = host.desk.charge(&brief, &scope, 0).expect("lease");
    tokio::time::sleep(life * 2).await;
    let sent = host.daemon.send(plain(), &brief, &lease).await;
    assert_eq!(refusal(sent), FaultKind::Permit(PermitRefusal::Expired));

    let foreign = PermitDesk::new(1)
        .expect("desk")
        .issue(scope, 999, TTL)
        .expect("permit");
    let sent = host.daemon.send(plain(), &foreign, &lease).await;
    assert_eq!(refusal(sent), FaultKind::Permit(PermitRefusal::Forged));

    assert_eq!(server.hits.load(Ordering::SeqCst), 0);
    assert!(host.send(plain()).await.is_ok());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_closes_connections_and_ends_the_daemon_in_time() {
    let server = serve(Reply::Endless).await;
    let idle = serve(Reply::Echo).await;
    let host = Host::new();
    host.send(call(Method::GET, &idle.origin))
        .await
        .expect("a connection that stays in the pool");
    let mut open = host
        .send(call(Method::GET, &server.origin))
        .await
        .expect("response");
    assert_eq!(open.chunk().await.expect("chunk").expect("data"), "first");
    let pid = host.daemon.pid().await.expect("pid");
    assert!(runs(pid));
    let old = call(Method::GET, &server.origin);
    let (permit, lease) = host.permit(&old, 999);

    assert!(host.desk.apply(PolicyChange::Epoch(2)));
    let revocation = host.daemon.revoke().await;
    assert_eq!(revocation.ended, Ended::Confirmed, "{revocation:?}");
    assert_eq!(revocation.closed, 1);
    assert!(revocation.gone);
    assert!(revocation.elapsed <= ACK_LIMIT, "{revocation:?}");
    assert!(!runs(pid));
    until("both connections close", || {
        server.closed.load(Ordering::SeqCst) == 1 && idle.closed.load(Ordering::SeqCst) == 1
    })
    .await;
    assert!(open.chunk().await.is_err(), "a cut response is an error");

    let refused = host.daemon.send(old, &permit, &lease).await;
    assert_eq!(refused.expect_err("old").kind(), FaultKind::Revoked);
    assert_eq!(host.daemon.pid().await, None);
    assert_eq!(host.daemon.revoke().await.ended, Ended::Idle);

    host.send(call(Method::GET, &idle.origin))
        .await
        .expect("a new permit starts a new daemon");
    assert_ne!(host.daemon.pid().await, Some(pid));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_daemon_that_does_not_confirm_is_killed_with_its_connections() {
    let server = serve(Reply::Endless).await;
    let host = Host::new();
    let mut open = host
        .send(call(Method::GET, &server.origin))
        .await
        .expect("response");
    assert!(open.chunk().await.expect("chunk").is_some());
    let pid = host.daemon.pid().await.expect("pid");
    assert!(runs(pid));
    freeze(pid);
    assert_eq!(server.closed.load(Ordering::SeqCst), 0);

    host.desk.apply(PolicyChange::LocalOnly(true));
    let revocation = host.daemon.revoke().await;
    assert_eq!(revocation.ended, Ended::Killed);
    assert!(revocation.gone);
    assert!(revocation.elapsed >= ACK_LIMIT);
    assert!(
        revocation.elapsed < ACK_LIMIT * 10,
        "{revocation:?} should follow the limit closely"
    );
    assert!(!runs(pid));
    until("the connection closes", || {
        server.closed.load(Ordering::SeqCst) == 1
    })
    .await;
    assert!(open.chunk().await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unread_response_holds_up_neither_others_nor_a_revocation() {
    let large = serve(Reply::Large(32 * 1024 * 1024)).await;
    let small = serve(Reply::Echo).await;
    let host = Host::new();
    let unread = host
        .send(call(Method::GET, &large.origin))
        .await
        .expect("response");
    let quick = host
        .send(call(Method::POST, &small.origin).body("quick"))
        .await
        .expect("response");
    assert_eq!(quick.text().await.expect("text"), "quick");
    let whole = host
        .send(call(Method::GET, &large.origin))
        .await
        .expect("response");
    let whole = whole.bytes().await.expect("body");
    assert_eq!(whole.len(), 32 * 1024 * 1024);
    host.desk.apply(PolicyChange::Withdrawn);
    let revocation = host.daemon.revoke().await;
    assert_eq!(revocation.ended, Ended::Confirmed, "{revocation:?}");
    assert!(unread.bytes().await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_response_closes_its_connection_only() {
    let server = serve(Reply::Endless).await;
    let host = Host::new();
    let first = host.send(call(Method::GET, &server.origin)).await;
    let mut second = host
        .send(call(Method::GET, &server.origin))
        .await
        .expect("response");
    drop(first);
    until("one connection closes", || {
        server.closed.load(Ordering::SeqCst) == 1
    })
    .await;
    assert!(second.chunk().await.expect("chunk").is_some());
    assert_eq!(server.closed.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_pinned_program_is_started() {
    let folder = tempfile::tempdir().expect("folder");
    let copy = folder.path().join("lattice-egressd");
    std::fs::copy(daemon_path(), &copy).expect("copy");
    let program = pinned(&copy);
    let server = serve(Reply::Echo).await;
    let trusted = Host::with(program.clone());
    trusted
        .send(call(Method::GET, &server.origin))
        .await
        .expect("a copy with the same content");
    drop(trusted);

    let mut changed = std::fs::read(&copy).expect("read");
    changed.push(0);
    std::fs::remove_file(&copy).expect("remove");
    std::fs::write(&copy, changed).expect("write");
    for program in [
        program,
        EgressdProgram {
            path: folder.path().join("missing"),
            pin: ProgramPin::of_file(&daemon_path()).expect("digest"),
        },
    ] {
        let host = Host::with(program);
        let refused = host.send(call(Method::GET, &server.origin)).await;
        assert_eq!(refused.expect_err("changed").kind(), FaultKind::Program);
        assert_eq!(host.daemon.pid().await, None);
    }
    assert_eq!(server.hits.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_adds_a_credential_for_its_origin_only() {
    let server = serve(Reply::Echo).await;
    let other = serve(Reply::Echo).await;
    let host = Host::new();
    let keep = |secret| {
        let credential = Credential::bearer("cloud", &server.origin, secret);
        host.vault.put(credential.expect("credential"));
    };
    keep("first-value");
    let named = |origin: &str| call(Method::GET, origin).credential("cloud");
    assert!(host.send(named(&server.origin)).await.is_ok());
    keep("later-value");
    assert!(host.send(named(&server.origin)).await.is_ok());
    let refused = host.send(named(&other.origin)).await;
    assert_eq!(refused.expect_err("origin").kind(), FaultKind::Credential);
    host.vault.remove("cloud");
    let refused = host.send(named(&server.origin)).await;
    assert_eq!(refused.expect_err("missing").kind(), FaultKind::Credential);
    let seen = server.seen.lock().expect("seen").clone();
    assert!(seen[0].contains("authorization: bearer first-value"));
    assert!(seen[1].contains("authorization: bearer later-value"));
    assert_eq!(seen.len(), 2);
    assert_eq!(other.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tunnel_is_paid_for_and_ends_with_its_permit() {
    let server = serve(Reply::Upgrade).await;
    let host = Host::new();
    let ask = || {
        call(Method::GET, &server.origin)
            .header(
                "connection".parse().expect("name"),
                "upgrade".parse().expect("value"),
            )
            .header(
                "upgrade".parse().expect("name"),
                "test".parse().expect("value"),
            )
    };
    let head = ask().head_bytes();
    let (permit, lease) = host.permit(&ask(), head + 10);
    let (response, tunnel) = host
        .daemon
        .tunnel(ask(), &permit, &lease)
        .await
        .expect("tunnel");
    assert_eq!(response.status(), 101);
    let mut tunnel = tunnel.expect("stream");
    let mut echo = [0u8; 10];
    tunnel.write_all(b"0123456789").await.expect("write");
    tunnel.read_exact(&mut echo).await.expect("read");
    assert_eq!(&echo, b"0123456789");
    let (later, _) = host.permit(&ask(), 4);
    tunnel.renewer().renew(&later).await.expect("renew");
    tunnel.write_all(b"more").await.expect("write");
    tunnel.read_exact(&mut echo[..4]).await.expect("read");
    assert_eq!(&echo[..4], b"more");
    tunnel.write_all(b"x").await.expect("accepted by the pipe");
    let ended = tunnel.read(&mut echo).await.expect_err("spent");
    assert_eq!(ended.kind(), std::io::ErrorKind::PermissionDenied);
    until("the connection closes", || {
        server.closed.load(Ordering::SeqCst) == 1
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daemon_ends_with_its_host_and_starts_again_after_a_crash() {
    let server = serve(Reply::Echo).await;
    let host = Host::new();
    host.send(call(Method::GET, &server.origin))
        .await
        .expect("response");
    let pid = host.daemon.pid().await.expect("pid");
    drop(host);
    until("the daemon ends", || !runs(pid)).await;

    let host = Host::new();
    host.send(call(Method::GET, &server.origin))
        .await
        .expect("response");
    let pid = host.daemon.pid().await.expect("pid");
    let mut kill = if cfg!(windows) {
        let mut kill = std::process::Command::new("taskkill");
        kill.args(["/F", "/PID"]);
        kill
    } else {
        let mut kill = std::process::Command::new("kill");
        kill.arg("-KILL");
        kill
    };
    let killed = kill.arg(pid.to_string()).status().expect("kill");
    assert!(killed.success());
    until("the daemon is gone", || !runs(pid)).await;
    let deadline = Instant::now() + PATIENCE;
    while host.send(call(Method::GET, &server.origin)).await.is_err() {
        assert!(Instant::now() < deadline, "a new daemon after the wait");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_ne!(host.daemon.pid().await, Some(pid));
}
