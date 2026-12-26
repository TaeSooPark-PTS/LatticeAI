//! Streams of packs that are not HTTP: sign-in, search, record and withdrawal.

use std::sync::Arc;
use std::time::Duration;

use lattice_egress::credentials::Vault;
use lattice_egress::egressd::{EgressdProgram, ProgramPin};
use lattice_egress::http_client::{HttpClientSpec, HttpPurpose};
use lattice_egress::permit::{PermitDesk, PolicyChange};
use lattice_egress::proxy::{
    Carried, ChainJournal, EgressAction, EgressJournal, EgressWire, OutboundProxy,
};
use lattice_egress::stream::StreamProtocol;
use lattice_egress::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

const WAIT: Duration = Duration::from_secs(5);
const PASSWORD: &str = "open sesame";

struct World {
    journal: Arc<ChainJournal>,
    proxy: Arc<OutboundProxy>,
}

fn world(daemon: bool) -> World {
    let journal = Arc::new(ChainJournal::default());
    let kept: Arc<dyn EgressJournal> = Arc::<ChainJournal>::clone(&journal);
    let desk = Arc::new(PermitDesk::new(1).expect("desk"));
    let vault = Arc::new(Vault::default());
    let proxy = if daemon {
        let path = std::path::PathBuf::from(env!("CARGO_BIN_EXE_lattice-egressd"));
        let pin = ProgramPin::of_file(&path).expect("pin");
        OutboundProxy::through_daemon(EgressdProgram { path, pin }, desk, vault, kept)
    } else {
        OutboundProxy::direct(desk, vault, kept)
    };
    World {
        journal,
        proxy: Arc::new(proxy),
    }
}

impl World {
    async fn open(
        &self,
        protocol: StreamProtocol,
        port: u16,
        password: &str,
    ) -> Result<EgressWire, Error> {
        let url = protocol.url(&format!("127.0.0.1:{port}")).expect("url");
        HttpClientSpec::new(HttpPurpose::PackStream)
            .build()
            .expect("client")
            .through(Arc::clone(&self.proxy))
            .open_wire(url, protocol, Some(("me", password)), Carried::default())
            .await
    }
}

async fn exact(stream: &mut TcpStream, length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    stream.read_exact(&mut bytes).await.expect("read");
    bytes
}

/// A mail server for one client. It tells when the client is gone.
async fn mail_server() -> (u16, oneshot::Receiver<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    let (gone, ended) = oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        stream.write_all(b"* OK here\r\n").await.expect("write");
        assert_eq!(exact(&mut stream, 15).await, b"L1 CAPABILITY\r\n");
        stream.write_all(b"L1 OK\r\n").await.expect("write");
        let login = format!("L2 LOGIN \"me\" \"{PASSWORD}\"\r\n");
        assert_eq!(exact(&mut stream, login.len()).await, login.as_bytes());
        stream.write_all(b"L2 OK\r\n").await.expect("write");
        let mut rest = Vec::new();
        let mut part = [0; 256];
        while let Ok(read @ 1..) = stream.read(&mut part).await {
            rest.extend_from_slice(&part[..read]);
            if stream.write_all(b"heard\r\n").await.is_err() {
                break;
            }
        }
        let _ = gone.send(rest);
    });
    (port, ended)
}

async fn signs_in_searches_and_ends(daemon: bool) {
    let world = world(daemon);
    let (port, ended) = mail_server().await;
    let mut wire = world
        .open(StreamProtocol::Imap, port, PASSWORD)
        .await
        .expect("signed in");
    wire.send(b"A1 NOOP\r\n", Carried::default())
        .await
        .expect("sent");
    assert_eq!(wire.receive(64, WAIT).await.expect("answer"), b"heard\r\n");
    let quiet = wire.receive(64, Duration::from_millis(20)).await;
    assert_eq!(quiet.expect("quiet"), b"");
    let leaked = format!("A2 SEARCH {PASSWORD}\r\n");
    let leaked = wire.send(leaked.as_bytes(), Carried::default()).await;
    assert!(leaked.expect_err("refused").denied().is_some());
    let joined = Carried {
        private_data: true,
        tainted_input: true,
    };
    assert!(wire.send(b"A3 NOOP\r\n", joined).await.is_err());
    let links = world.journal.links();
    let count = |action| {
        links
            .iter()
            .filter(|link| link.event.action == action)
            .count()
    };
    assert_eq!(count(EgressAction::Send), 2);
    assert_eq!(count(EgressAction::Refused), 2);
    assert!(links.iter().all(|link| link.event.purpose == "pack stream"));
    assert!(!format!("{links:?}").contains(PASSWORD));
    world.proxy.apply(PolicyChange::Withdrawn).await;
    assert!(wire.receive(64, WAIT).await.is_err());
    assert!(wire.send(b"A4 NOOP\r\n", Carried::default()).await.is_err());
    let rest = tokio::time::timeout(WAIT, ended).await.expect("closed");
    assert_eq!(rest.expect("server"), b"A1 NOOP\r\n");
}

#[tokio::test]
async fn a_stream_signs_in_searches_and_ends() {
    signs_in_searches_and_ends(false).await;
}

#[tokio::test]
async fn a_stream_through_the_daemon_does_the_same() {
    signs_in_searches_and_ends(true).await;
}

#[tokio::test]
async fn a_short_password_or_an_unknown_address_reaches_nobody() {
    let world = world(true);
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let port = listener.local_addr().expect("address").port();
    assert!(world
        .open(StreamProtocol::Imap, port, "short")
        .await
        .is_err());
    let client = HttpClientSpec::new(HttpPurpose::PackStream)
        .build()
        .expect("client")
        .through(Arc::clone(&world.proxy));
    let url = StreamProtocol::Imap
        .url("mail.example.com:993")
        .expect("url");
    let refused = client
        .open_wire(url, StreamProtocol::Imap, None, Carried::default())
        .await;
    assert!(refused.expect_err("refused").denied().is_some());
    let reached = tokio::time::timeout(Duration::from_millis(50), listener.accept()).await;
    assert!(reached.is_err());
}
