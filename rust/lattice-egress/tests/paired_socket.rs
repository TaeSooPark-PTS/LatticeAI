//! The socket between paired devices: rule, record, permit and withdrawal.

use std::future::poll_fn;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use lattice_egress::credentials::Vault;
use lattice_egress::permit::{PermitDesk, PolicyChange};
use lattice_egress::proxy::{
    open_relay, ChainJournal, EgressAction, EgressEvent, EgressJournal, JournalError,
    OutboundProxy, PairedSocket,
};
use lattice_egress::Url;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

impl Journal {
    fn count(&self, action: EgressAction) -> usize {
        let links = self.chain.links();
        links
            .iter()
            .filter(|link| link.event.action == action)
            .count()
    }
}

fn rig() -> (Arc<OutboundProxy>, Arc<Journal>) {
    let journal = Arc::new(Journal::default());
    let kept: Arc<dyn EgressJournal> = Arc::<Journal>::clone(&journal);
    let desk = Arc::new(PermitDesk::new(1).expect("desk"));
    let proxy = OutboundProxy::direct(desk, Arc::new(Vault::default()), kept);
    (Arc::new(proxy), journal)
}

fn here() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

async fn send(socket: &PairedSocket, bytes: &[u8], to: SocketAddr) -> io::Result<()> {
    loop {
        match socket.try_send(bytes, to) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                poll_fn(|context| socket.poll_writable(context)).await?;
            }
            sent => return sent,
        }
    }
}

async fn receive(socket: &PairedSocket) -> io::Result<(Vec<u8>, SocketAddr)> {
    let mut buffer = [0u8; 2048];
    let (size, from) = poll_fn(|context| socket.poll_recv(context, &mut buffer)).await?;
    Ok((buffer[..size].to_vec(), from))
}

#[tokio::test]
async fn a_datagram_is_recorded_before_it_is_sent_and_an_answer_needs_no_approval() {
    let (proxy, journal) = rig();
    let one = PairedSocket::open_on(here(), Arc::clone(&proxy)).expect("socket");
    let two = PairedSocket::open_on(here(), Arc::clone(&proxy)).expect("socket");
    let to = two.local_addr().expect("address");
    one.approve(to).expect("nearby");
    let first = one.try_send(b"hello", to).expect_err("not paid yet");
    assert_eq!(first.kind(), io::ErrorKind::WouldBlock);
    send(&one, b"hello", to).await.expect("sent");
    assert_eq!(journal.count(EgressAction::Send), 1);
    let (bytes, from) = receive(&two).await.expect("received");
    assert_eq!(bytes, b"hello");
    send(&two, b"answer", from).await.expect("answered");
    assert_eq!(receive(&one).await.expect("received").0, b"answer");
    assert_eq!(journal.count(EgressAction::Send), 2);
    let link = &journal.chain.links()[0];
    assert_eq!(link.event.purpose, "paired device");
    assert_eq!(link.event.origin, format!("https://{to}"));
}

#[tokio::test]
async fn nothing_goes_to_a_stranger_or_beyond_the_local_network() {
    let (proxy, journal) = rig();
    let one = PairedSocket::open_on(here(), Arc::clone(&proxy)).expect("socket");
    let two = PairedSocket::open_on(here(), Arc::clone(&proxy)).expect("socket");
    let stranger = two.local_addr().expect("address");
    send(&one, b"hello", stranger).await.expect("dropped");
    assert!(
        tokio::time::timeout(Duration::from_millis(100), receive(&two))
            .await
            .is_err()
    );
    for outside in ["8.8.8.8:443", "[2606:4700::1111]:443"] {
        let error = one
            .approve(outside.parse().expect("address"))
            .expect_err(outside);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }
    for near in ["192.168.1.4:9", "100.80.1.2:9", "10.0.0.8:9"] {
        one.approve(near.parse().expect("address")).expect(near);
    }
    assert!(PairedSocket::open_on("8.8.8.8:0".parse().expect("address"), proxy).is_err());
    assert_eq!(journal.count(EgressAction::Send), 0);
}

#[tokio::test]
async fn nothing_is_sent_when_the_record_cannot_be_kept() {
    let (proxy, journal) = rig();
    let one = PairedSocket::open_on(here(), Arc::clone(&proxy)).expect("socket");
    let two = PairedSocket::open_on(here(), proxy).expect("socket");
    let to = two.local_addr().expect("address");
    one.approve(to).expect("nearby");
    journal.broken.store(true, Ordering::SeqCst);
    send(&one, b"hello", to).await.expect("dropped");
    assert!(
        tokio::time::timeout(Duration::from_millis(100), receive(&two))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_change_of_policy_closes_the_socket_at_once_and_local_only_opens_none() {
    let (proxy, _) = rig();
    let one = Arc::new(PairedSocket::open_on(here(), Arc::clone(&proxy)).expect("socket"));
    let to = here();
    let waiting = Arc::clone(&one);
    let reader = tokio::spawn(async move { receive(&waiting).await });
    tokio::task::yield_now().await;
    let done = proxy.apply(PolicyChange::Epoch(2)).await.expect("applied");
    assert_eq!(done.disclosed.len(), 1);
    assert!(one.is_closed());
    let ended = tokio::time::timeout(Duration::from_secs(2), reader)
        .await
        .expect("woken")
        .expect("joined");
    assert!(ended.is_err());
    assert!(one.try_send(b"late", to).is_err());
    assert!(one.approve(to).is_err());
    assert!(PairedSocket::open_on(here(), Arc::clone(&proxy)).is_ok());
    proxy.apply(PolicyChange::LocalOnly(true)).await;
    assert!(PairedSocket::open_on(here(), proxy).is_err());
}

/// An address of this machine that counts as another one. No packet is sent to find it.
fn far_address() -> std::net::IpAddr {
    if cfg!(windows) {
        // WHY: only Unix takes the unspecified address for this machine.
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").expect("socket");
        socket.connect("192.0.2.1:9").expect("a network");
        return socket.local_addr().expect("address").ip();
    }
    std::net::Ipv4Addr::UNSPECIFIED.into()
}

#[tokio::test]
async fn a_relay_stream_is_recorded_and_ends_when_permits_are_withdrawn() {
    let (proxy, journal) = rig();
    let listener = tokio::net::TcpListener::bind((far_address(), 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("address").port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut got = [0u8; 6];
        stream.read_exact(&mut got).await.expect("read");
        stream.write_all(&got).await.expect("write");
        stream.read(&mut got).await
    });
    let relay = Url::parse(&format!("https://{}:{port}", far_address())).expect("url");
    let mut near = open_relay(&relay, Some(Arc::clone(&proxy)))
        .await
        .expect("stream");
    near.write_all(b"sealed").await.expect("write");
    let mut back = [0u8; 6];
    near.read_exact(&mut back).await.expect("read");
    assert_eq!(&back, b"sealed");
    assert!(journal.count(EgressAction::Send) >= 1);
    assert_eq!(journal.chain.links()[0].event.purpose, "device relay");
    proxy.apply(PolicyChange::Withdrawn).await;
    assert_eq!(near.read(&mut back).await.expect("ended"), 0);
    let _ = server.await.expect("joined");
}
